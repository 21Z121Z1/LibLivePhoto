# 原生 SDK 集成

[English](NATIVE_SDK.md)

C ABI、Java/JNI、Swift、Android 服务和 WASM 共享 `liblivephoto-interface` 的请求格式。各入口读取不可变的输入字节，返回独立持有的 LLP1 响应。调用方决定如何写出文件。CLI 使用同一套操作并负责写入磁盘。

## 主机 SDK 压缩包

在对应标签的源码目录使用 Python 3.11+、完整 JDK 21 和 Rust 构建。下例验证 Linux x86_64 压缩包，其他平台换成对应的文件名。

```sh
python3 scripts/package_native.py
python3 scripts/test_packaged_sdk.py dist/liblivephoto-linux-x86_64-sdk.zip
```

压缩包含 `bin/` 下的 CLI、`lib/` 下的动态库与静态库、`include/liblivephoto.h`、使用 Java 8 字节码的 `java/liblivephoto-java.jar`，以及 `docs/` 下的 CLI 和 C ABI 指南、源码版本、文件哈希和锁定依赖的声明。CI 在 Linux x86_64、macOS arm64 和 Windows x86_64 上验证解包后的 SDK。Java 示例通过包内 JAR 编译，运行时加载解包后的 release 库。正式版压缩包见 [Releases](https://github.com/21Z121Z1/LibLivePhoto/releases)。

## C ABI 和 LLP1

使用包内的 `include/liblivephoto.h` 或源码中的 `native/include/liblivephoto.h`，链接 `livephoto_native`。

```c
#include "liblivephoto.h"
#include <stdio.h>

int main(void) {
    const uint8_t request[] = "{\"action\":\"version\"}";
    if (llp_api_version() != 1) return 1;
    LLPResponse *response = llp_process(request, sizeof request - 1, NULL, 0, NULL, 0);
    if (response == NULL) return 1;
    size_t length = llp_response_len(response);
    size_t written = fwrite(llp_response_data(response), 1, length, stdout);
    llp_response_free(response);
    return written == length ? 0 : 1;
}
```

- `llp_api_version()` 返回 `1`。`llp_process` 接受 UTF-8 请求 JSON 和最多两段不可变的输入字节。长度为零时可传 `NULL`。调用方保证同步调用期间指针和字节区间可读。
- 响应句柄及 `llp_response_data` 返回的字节由 Rust 持有。需要继续使用的字节应在释放前复制，每个有效句柄只调用一次 `llp_response_free`。指针操作和 JNI 导出集中在原生 crate，核心、格式和共享接口 crate 禁止 unsafe Rust。
- LLP1 以 `LLP1` 开头，接大端 `u32` 长度、UTF-8 `{"success":...,"metadata":...}` 头部，以及大端 `u32` 文件数。每个文件依次包含带长度的 MIME 和文件名、大端 `i64` 资源 ID（无 ID 时为 `-1`）、带长度的原始字节。各长度均为大端 `u32`。
- 源数据合计最多 128 MiB，请求 JSON 最多 1 MiB，响应最多 320 MiB，其中 JSON 最多 64 MiB、文件最多 4,096 个。媒体时间由十进制字符串 `value` 和整数 `timescale` 表示。操作元数据中的字节偏移使用十进制字符串。

## 请求与结果

- `metadata` 返回数据块区间、限定长度的原始字节、声明及源文件校验结果。`extract-metadata` 按 `blockIds`（CLI 的 `--blocks`）复制整个数据块，所有输出块合计最多 128 MiB。`rawBlocksMayContainCodedItemsOrVendorVideo` 提示其中可能含编码 HEIF 项或厂商视频尾部。`classify-metadata` 读取序列化集合，并将 `verifiedMotion` 设为 `false`。
- `extract` 将缺少的可选 XMP 列在 `unavailable` 中。使用输出文件前先读取 `success` 和操作元数据。检查不通过时返回 `success: false`。
- `conformance` 接受单个输入和 `profile`。HEIF 用 `heif-color-2025`，原始 ICC 用 `icc-structure-v4.4`，视频用 `google-video-container-1.0` 并传入有序 `trackIds`，第一项为主轨道，第二项可省略。CLI 的 `--tracks` 和 Java 的 `new Request("conformance").option("profile", ...).tracks(...)` 设置同一组字段。报告列出规则及 `Violation`、`Unsupported`、`Recommendation` 问题。见[核心集成](CORE_INTEGRATION.zh-CN.md)。
- 轨道重封装保留支持的自包含布局中的编码样本和精确时间，报告显式精简、丢弃的内容。遇到含未知引用的布局会报错。见 [CLI 轨道操作](CLI.zh-CN.md#轨道操作)。

## Java、Android 与 WASM

- Java 应用引入 JAR，并设置 `-Dliblivephoto.native.path=/absolute/library`。Java 入口支持字节、路径和借用的 `FileChannel` 区间，按位置读取。取消后会停止排队或读取，并丢弃同步 Rust 操作迟到的结果。见 [Java/JNI](../java/README.zh-CN.md)。
- Android AAR 提供四个绑定服务，元数据解析服务运行在隔离进程中。Binder 传递控制消息和文件描述符区间，响应通过管道返回。`conformance` 与轨道重封装使用应用内 JNI。构建、服务上限和安装 APK 后的测试见 [Android](../android/README.zh-CN.md)。
- 浏览器的 `web/dist/operation-pkg` 和 Node 的 `web/dist/operation-node` 都导出 `process_operation(requestJSON, primaryBytes, movieBytes)`，返回 LLP1 字节。网页检查器使用独立模块。见 [Web](../web/README.zh-CN.md)。

## Apple 静态核心

安装 Xcode 及 Rust 目标 `aarch64-apple-ios`、`aarch64-apple-ios-sim`、`x86_64-apple-ios`。

```sh
python3 scripts/package_apple.py
python3 scripts/test_apple_simulator.py
```

`dist/apple/LibLivePhotoCore.xcframework` 包含 iOS arm64 与模拟器 arm64/x86_64 静态库、头文件和依赖声明。宿主链接对应版本，保留并导出 `llp_*` 符号，再用 `RustCoreBridge(linkedCore: true)`。模拟器测试使用 `-force_load` 和 `-export_dynamic`。最终应用由宿主签名。macOS 也可以用 `RustCoreBridge(libraryURL:)` 加载本地 dylib。

测试工具用 iOS SDK 编译 Swift、链接 Rust，在自行创建的模拟器上执行解析、提取、AGTM 与错误用例，完成后删除该模拟器。共享语法套件的 42 项用例覆盖原始 ICC、AAC 声明、紧凑样本表、字节保留和精确时间，运行于 CLI、C、JNI、Swift、浏览器与 Node WASM。Android 通过应用内 JNI 跑配置和重封装用例，通过 Binder 测试解析、构建、提取和 AGTM。见 [Apple](../apple/README.zh-CN.md)、[语法样本](../fixtures/syntax/README.zh-CN.md)与[实机记录](COMPATIBILITY.zh-CN.md#实机验证)。
