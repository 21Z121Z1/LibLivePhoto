# Android bound services (API 26+)

[简体中文](README.zh-CN.md)

The experimental AAR includes the Java API, JNI libraries for `arm64-v8a` and `x86_64`, AIDL, and four services. The metadata parser runs in an isolated process. Builder, checker, and extractor run in separate app processes and are available to the owning app.

## Build and add the AAR

From the repo root on Linux, use Python 3.11+, a full JDK 21, and an installed Android SDK and NDK with licenses accepted. Set `ANDROID_SDK_ROOT` or pass `--sdk` to the build script. Select the NDK with `ANDROID_NDK_HOME` or `--ndk` if needed.

```sh
rustup target add aarch64-linux-android x86_64-linux-android
python3 scripts/build_android.py
```

Add `android/build/liblivephoto-android.aar` as a local dependency. The AAR includes its Android manifest and JNI shrinker rule. The host opens the input using its existing file access and supplies file descriptors. The service manifest declares the bindings without media or Internet permissions.

## Read metadata

Call this from a worker thread with a file your app can open. The host owns the input descriptor. `execute` duplicates it before returning.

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

Use `MotionPhotoClient.Source.range(fd, offset, length)` for a slice of the input. Reads are positional and leave the host's cursor and descriptor intact. For memory inputs use `NativeEngine` directly or provide a host-owned temporary descriptor.

| Service | Requests in addition to `version` |
| --- | --- |
| `MetadataParserService` | `parse`, `metadata`, `extract-metadata`, `classify-metadata`, `xmp`, `agtm` |
| `MotionPhotoBuilderService` | `build` |
| `MotionPhotoCheckerService` | `check` |
| `MotionPhotoExtractorService` | `extract`, `extract-metadata`, `agtm` |

Build from two independent inputs with `new Request("build").inputKind("parts").target("google-jpeg").time(new ExactTime(13, 16))`. Use `new Request("extract").option("video", true).option("still", false).option("xmp", false)` for just the video. Request options, including provider filters, follow the [shared interface](../NATIVE_SDK.md).

## Limits and lifetime

- Each service accepts 32 MiB of combined input, up to 65,536 UTF-16 code units of request JSON, one running job, and two queued jobs. Input reads require a seekable descriptor. Binder carries request, progress, and status messages. The LLP1 response travels through a reliable pipe with a 160 MiB client limit.
- Read `NativeResult.success` and `metadata` before writing output. The service accepts a pipe for output and the host writes files from the decoded result. Connection, IPC, and truncated responses complete the future exceptionally.
- Cancel to stop queued work or reads and discard late results. A synchronous Rust operation can finish after cancellation. Closing the client cancels its active operations, and callback-process death cancels service work. Dispatch progress and results to your UI thread if needed.

## Test the installed APK

On an authorized emulator or device, run `python3 scripts/test_android.py`. The build signs a test APK using synthetic media and a local ignored test key. The harness waits up to 120 seconds and 40 readiness attempts for package/activity services and a clean `pm list packages` response. It treats exit 224, timeouts and invalid output as errors.

The six scopes (`core`, `metadata`, `lifecycle`, `concurrency`, `syntax`, `vendor`) must pass all 156 assertions and remove the confirmed test APK. Each scope has 240 seconds and each operation 40 seconds. The receipt's `bind_deadline_seconds` is the 20-second `ready()` future wait after synchronous `bindService` returns. The scope timer includes the bind call. Connections are sequential. Lifecycle runs eight parses and concurrency exercises three pipe readers and a two-caller cancellation race.

Results are written under `android/build/acceptance-*/`, including command output and exit codes, scope logs, crash-buffer and package `exit-info` snapshots, and a runtime receipt. Instrumentation reports its phases in status bundles. The harness records bind events, service PID and future-wait time, plus service lifecycle and work traces from debuggable apps. CI stdout includes failed ADB results and the final receipt. Treat exit descriptions as diagnostic text. Run `python3 scripts/test_android_harness.py` for host-side fault injection.

See the [project README](../README.md), [AIDL guide](https://developer.android.com/develop/background-work/services/aidl), and [ParcelFileDescriptor reference](https://developer.android.com/reference/android/os/ParcelFileDescriptor).
