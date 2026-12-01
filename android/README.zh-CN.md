# Android 绑定服务（API 26+）

[English](README.md)

实验性 AAR 包含 Java API、`arm64-v8a` 和 `x86_64` JNI 库、AIDL 和四个绑定服务。元数据解析器运行在隔离进程中。构建、检查和提取服务各自运行在宿主应用的独立进程中，仅供所属应用调用。

## 构建并接入 AAR

在 Linux 的仓库根目录运行。需要 Python 3.11+、完整 JDK 21，以及已安装且已接受许可的 Android SDK 和 NDK。设置 `ANDROID_SDK_ROOT` 或向脚本传入 `--sdk`。需要指定 NDK 时使用 `ANDROID_NDK_HOME` 或 `--ndk`。

```sh
rustup target add aarch64-linux-android x86_64-linux-android
python3 scripts/build_android.py
```

将 `android/build/liblivephoto-android.aar` 加为本地依赖，其中已包含服务清单和 JNI 混淆保留规则。宿主用自身已有权限打开文件并交出描述符，服务清单无需声明媒体或联网权限。

## 读取元数据

在工作线程中调用，传入宿主能打开的文件。输入描述符由调用方持有，`execute` 返回前会复制它。

```java
import android.content.Context;
import android.os.ParcelFileDescriptor;
import java.io.File;
import java.util.concurrent.TimeUnit;
import org.liblivephoto.NativeResult;
import org.liblivephoto.Request;
import org.liblivephoto.android.MetadataParserService;
import org.liblivephoto.android.MotionPhotoClient;

final class ReadMetadata {
    static NativeResult read(Context context, File file) throws Exception {
        try (MotionPhotoClient client = new MotionPhotoClient(context, MetadataParserService.class);
             ParcelFileDescriptor fd = ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY)) {
            client.ready().get(20, TimeUnit.SECONDS);
            return client.execute(new Request("metadata"), MotionPhotoClient.Source.whole(fd), null, null)
                .result().get(40, TimeUnit.SECONDS);
        }
    }
}
```

要读取输入中的一段字节，使用 `MotionPhotoClient.Source.range(fd, offset, length)`。按位置读取会保留宿主的游标，描述符也由宿主关闭。内存数据可直接交给 `NativeEngine`，也可通过宿主持有的临时描述符传入。

| 服务 | 除 `version` 外的操作 |
| --- | --- |
| `MetadataParserService` | `parse`、`metadata`、`extract-metadata`、`classify-metadata`、`xmp`、`agtm` |
| `MotionPhotoBuilderService` | `build` |
| `MotionPhotoCheckerService` | `check` |
| `MotionPhotoExtractorService` | `extract`、`extract-metadata`、`agtm` |

用两份独立素材构建时，可用 `new Request("build").inputKind("parts").target("google-jpeg").time(new ExactTime(13, 16))`。只提取视频可用 `new Request("extract").option("video", true).option("still", false).option("xmp", false)`。提供者筛选等选项遵循[共享接口](../NATIVE_SDK.zh-CN.md)。

## 上限和生命周期

- 每个服务接收合计最多 32 MiB 的输入、最多 65,536 个 UTF-16 代码单元的请求 JSON，同时运行一个任务，排队最多两个。输入须是可定位的描述符。Binder 传递请求、进度和状态，LLP1 响应走可靠管道，客户端上限为 160 MiB。
- 写出文件前先读 `NativeResult.success` 和 `metadata`。服务只接收管道作为输出，由宿主用解码后的结果写文件。连接、IPC 或响应截断会使 future 异常结束。
- 取消会停止排队或读取，丢弃迟到的结果。同步 Rust 操作可能在取消后完成。关闭客户端会取消其活动操作，回调进程退出也会取消服务端任务。UI 更新由调用方切换到 UI 线程。

## 安装 APK 后测试

在有授权的模拟器或设备上运行 `python3 scripts/test_android.py`。构建脚本使用合成素材和本地测试密钥签署测试 APK，密钥由 Git 忽略。工具等待包管理和 Activity 服务就绪，最多 120 秒、40 次探测，并要求 `pm list packages` 返回干净的成功结果。退出码 224、超时和异常输出都按错误处理。

`core`、`metadata`、`lifecycle`、`concurrency`、`syntax`、`vendor` 六项须通过全部 156 个断言，并删除已确认安装的测试 APK。每项限时 240 秒，操作限时 40 秒。运行记录中的 `bind_deadline_seconds` 指同步 `bindService` 返回后等待 `ready()` 完成的 20 秒，绑定调用本身计入整项限时。服务逐个连接，生命周期用例执行八次解析，并发用例检查三个管道读取器及两个调用方竞争取消。

结果保存在 `android/build/acceptance-*/`，包括命令输出和退出码、各项日志、crash 缓冲区和包级 `exit-info` 快照，以及运行记录。instrumentation 通过状态 bundle 上报阶段。工具记录绑定事件、服务 PID、future 等待时长，以及可调试应用的服务生命周期和任务轨迹。CI 标准输出包含失败的 ADB 结果和最终运行记录。进程退出描述用于诊断。主机故障注入用 `python3 scripts/test_android_harness.py`。

另见[项目 README](../README.zh-CN.md)、[AIDL 指南](https://developer.android.com/develop/background-work/services/aidl)和 [ParcelFileDescriptor 文档](https://developer.android.com/reference/android/os/ParcelFileDescriptor)。
