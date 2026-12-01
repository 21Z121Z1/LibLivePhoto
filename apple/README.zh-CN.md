# Apple Swift 适配层

[English](README.md)

`LibLivePhotoApple` 是面向 macOS 13+ 和 iOS 16+ 的实验性 Swift 包，使用 PhotoKit、PhotosUI 和 AVFoundation。从 `apple/` 加入该包，并链接 `LibLivePhotoApple` 产品。

## 构建并检查文件

在 macOS 上安装 Rust 和 Swift 5.9 或更新版本，然后从源码根目录运行：

```sh
cargo build --locked -p liblivephoto-native
LIBLIVEPHOTO_NATIVE_LIBRARY="$PWD/target/debug/liblivephoto_native.dylib" \
    swift test --package-path apple
```

传入本地 dylib 的 URL 和动态照片的 URL，例如 `web/public/demo/motion-photo.jpg`：

```swift
import Foundation
import LibLivePhotoApple

func inspect(_ file: URL, library: URL) throws -> InspectionManifest {
    let core = try RustCoreBridge(libraryURL: library)
    let result = try core.inspect(primary: Data(contentsOf: file))
    guard result.success else {
        throw LivePhotoAdapterError.nativeFailure(String(decoding: result.headerJSON, as: UTF8.self))
    }
    return try result.inspectionManifest()
}
```

`RustCoreBridge` 在释放 Rust 句柄前复制 LLP1 字节。用 `headerJSON` 保留原始报告，宿主同时保留原文件及其资源 URL。可以用 `InspectionManifest.decode` 解码独立的 v1 清单。测试清单由 `liblivephoto-bridge` 读取仓库内的 Apple 配对生成。浏览器使用 [WASM 绑定](../web/README.zh-CN.md)。

iOS 应用可嵌入并签署原生库，或链接静态 XCFramework 后使用 `RustCoreBridge(linkedCore: true)`。链接时保留并导出桥接层需要的 C 符号。见[原生 SDK 打包说明](../NATIVE_SDK.zh-CN.md#apple-静态核心)。

桥接层接收合计最多 128 MiB 的输入及最多 1 MiB 的请求 JSON。响应最多 320 MiB，其中 JSON 头部最多 64 MiB，文件最多 4,096 个，MIME 和文件名字段各最多 4,096 字节，单个文件最多 256 MiB。

## PhotoKit 操作

| API | 用法 |
| --- | --- |
| `PhotoKitAdapter.load` | 加载本地静图与配对视频。用 `resources(for:)` 读取完整资源列表。 |
| `PhotoKitAdapter.export` | 导出选中的资源到新路径。`maxBytes` 默认为 128 MiB，I/O 失败可能留下部分文件。 |
| `PhotoKitAdapter.importPair` | 宿主取得图库权限后，将静图和视频作为 `.photo` 与 `.pairedVideo` 复制到图库。 |
| `NativePlayback` | 包装系统播放视图、播放状态和静音。iOS 提供公开的播放手势接口，macOS 的 `playbackGestureAccess` 报告该手势不可用。 |
| `PhotoKitAdapter.editingInput` | 读取已授权的资产，显式指定网络、进度、取消和调整数据处理。 |
| `NativeEditingSession` | 设置帧处理器和 `[0, 1]` 内的有限音量。附上宿主的调整数据后调用 `save`，再用已有图库权限调用 `PhotoKitAdapter.commitEdit`，将结果提交给同一个资产。 |
| `CaptureContract` | 校验宿主拍摄会话的设置。跨平台能力接口将拍摄和 Photos 私有效果报告为不可用。 |

操作期间保留会话和操作对象，每个编辑上下文一次执行一个预览或保存任务。更新界面时把回调切换到 UI actor。提交前取消会结束操作，进入不可取消的提交后，`cancel()` 返回 `false`。异步检查会在同步 Rust 操作返回后丢弃已取消的结果。

## 模拟器测试

在安装 Xcode 并构建静态核心后运行 `python3 scripts/test_apple_simulator.py`。工具校验 iPhoneSimulator SDK，默认选择已安装且兼容的最低 iOS 版本（至少 iOS 16）。可用 `--runtime IDENTIFIER` 和 `--device-type IDENTIFIER` 指定已安装的兼容版本和机型，默认机型优先选兼容的 iPhone SE。工具在编译子进程设置 `SDKROOT`，并记录所选 SDK 和运行时。

`bootstatus` 超时后，只有本次创建的模拟器处于 `Booted` 状态才会启动原生测试进程。进程限时 120 秒，须通过断言并输出运行时身份。工具记录启动进度、限定范围的日志和本次模拟器 UUID 的清理结果。主机侧的七项故障注入测试用 `python3 scripts/test_apple_harness.py` 运行。

macOS 测试加载仓库生成的本地配对并比较导出资源的字节。图库导入、编辑和实际播放/HDR 测试使用有权限的图库和设备。另见 [Apple API 映射](../APPLE_API_ARCHITECTURE.zh-CN.md)和[项目 README](../README.zh-CN.md)。
