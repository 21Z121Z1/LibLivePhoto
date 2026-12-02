# Java/JNI 接口

[English](README.md)

实验性 Java/JNI 绑定使用公开的 Java 8 API。Android 上的文件、路径和通道接口要求 API 26+。从仓库根目录用完整 JDK 21 和 Rust 构建。

## 构建与接入

```sh
cargo build --locked -p liblivephoto-native
python3 scripts/package_java.py
```

将 `java/build/liblivephoto-java.jar` 加入 classpath。通过 `-Dliblivephoto.native.path=/absolute/path/to/the/library` 指定库的绝对路径，或将 `livephoto_native` 放入平台库搜索路径。从源码构建的原生库位于 `target/debug/`。

用该 JAR 编译下面的示例，再从源码根目录运行：

```java
import java.nio.file.Paths;
import org.liblivephoto.ExactTime;
import org.liblivephoto.Input;
import org.liblivephoto.NativeEngine;
import org.liblivephoto.NativeResult;

public final class MotionPhotoExample {
    public static void main(String[] args) throws Exception {
        NativeEngine engine = new NativeEngine();
        NativeResult built = engine.build(
            Input.path(Paths.get("web/public/demo/cover.jpg")),
            Input.path(Paths.get("web/public/demo/motion.mp4")),
            new ExactTime(13, 16), "google-jpeg");
        if (!built.success) throw new IllegalStateException(built.headerJson);

        NativeResult parsed = engine.parse(Input.bytes(built.files.get(0).copyBytes()));
        if (!parsed.success) throw new IllegalStateException(parsed.headerJson);
        System.out.println(parsed.headerJson);
    }
}
```

## 输入和操作

- `Input.bytes` 检查大小后复制输入数组。`Input.path` 自行打开和关闭通道。`Input.range(FileChannel, offset, length)` 借用宿主文件或 Android `ParcelFileDescriptor` 适配器提供的通道，按位置读取指定区间。操作期间请保持通道打开，并协调对文件的外部写入。
- `NativeEngine` 提供解析、检查、提取、构建、元数据和 AGTM 方法。`extractMetadata` 在合计输出上限内复制完整数据块，并标记原始或编码内容。`classifyMetadata` 对已序列化的元数据集合做分类。
- 将 `Request` 交给 `execute` 可指定提供者筛选、独立素材关联、Apple 配对标识、侧车或丢弃策略、资源选择、轨道导入及删除和优化。请求遵循[共享 JSON 约定](../docs/NATIVE_SDK.zh-CN.md#请求与结果)。

## 输出和上限

| 项目 | 上限 |
| --- | --- |
| 合计输入字节 | 128 MiB |
| 请求 JSON | Java 端最多 1,048,576 个 UTF-16 代码单元，JNI 端的 UTF-8 字节最多 1 MiB |
| LLP1 响应 | 320 MiB，最多 4,096 个文件。MIME 和文件名字段各最多 4,096 字节，单文件最多 256 MiB。 |
| JSON 头部 | 64 MiB，嵌套深度最多 128，最多 1,048,576 个值，每个数字最多 1,024 个字符 |
| 检查报告的帧时间 | 所有轨道合计最多 100,000 项。超限时相应的时间列表标为不可用，原影片仍可提取。 |

`NativeResult` 提供 `success`、解析后的 `metadata` 和原始 `headerJson`。根据操作读取 `valid`、AGTM 的 `samples`、计划阻断原因和资源处理结果。解码器拒绝重复键与无效 UTF-8，JSON 数字使用 `BigDecimal`，媒体时间保持十进制字符串。

输出文件持有原始字节、MIME、文件名和资源 ID。`data()` 返回只读缓冲区，`copyBytes()` 返回新数组，`writeNew` 独占创建新路径。文件由调用方写出。JNI 返回托管数据，Rust panic 会转换为失败结果。C 调用方的所有权规则见 [C ABI 说明](../docs/NATIVE_SDK.zh-CN.md#c-abi-和-llp1)。

## 异步调用和测试

`submit` 使用调用方的 `Executor`。读取阶段报告实际字节数，原生阶段为不确定进度。取消会停止排队或读取，并在同步原生操作结束后丢弃结果。完成或取消操作的线程负责调用回调。

使用 JDK 21 运行 `cargo run --locked --manifest-path tools/xtask/Cargo.toml -- test-java`，以 `--release 8` 编译并执行主机 JNI 测试。冒烟测试构建并检查动态照片，验证字节、路径和描述符区间输入、原样提取视频、精确时间、取消和响应生命周期。另见 [Android 服务测试](../android/README.zh-CN.md#安装-apk-后测试)和[项目 README](../README.zh-CN.md)。
