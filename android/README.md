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
| `MetadataParserService` | `probe`, `parse`, `metadata`, `extract-metadata`, `classify-metadata`, `xmp`, `agtm` |
| `MotionPhotoBuilderService` | `build` |
| `MotionPhotoCheckerService` | `check` |
| `MotionPhotoExtractorService` | `demux`, `strip`, `extract`, `extract-metadata`, `agtm` |

Build from two independent inputs with `new Request("build").inputKind("parts").target("google-jpeg").time(new ExactTime(13, 16))`. Use `new Request("extract").option("video", true).option("still", false).option("xmp", false)` for just the video. Request options, including provider filters, follow the [shared interface](../docs/NATIVE_SDK.md).

`MotionPhotoClient.probe`, `demux`, `strip` and `extractVideo` provide convenience methods. JNI exposes `NativeEngine.probeFd` and `processStreamFd` (Unix/Android descriptors). Reads preserve the host cursor; video is copied in chunks, and still rewriting can require bounded buffering. The 2 GiB input budget does not increase the client response limit: use the Rust CLI for exports exceeding 160 MiB. Smaller files retain the existing extraction contract, including vendor selection and resource IDs.

## Limits and lifetime

- Legacy snapshot requests accept 32 MiB of combined input; `probe` and supported single-file exports above 32 MiB use the descriptor path, with a 2 GiB input cap, up to 65,536 UTF-16 code units of request JSON, one running job, and two queued jobs. Input reads require a seekable descriptor. Binder carries request, progress, and status messages. The LLP1 response travels through a reliable pipe with a 160 MiB client limit.
- Read `NativeResult.success` and `metadata` before writing output. The service accepts a pipe for output and the host writes files from the decoded result. Connection, IPC, and truncated responses complete the future exceptionally.
- Cancel to stop queued work or reads and discard late results. A synchronous Rust operation can finish after cancellation. Closing the client cancels its active operations, and callback-process death cancels service work. Dispatch progress and results to your UI thread if needed.

See the [project README](../README.md), [AIDL guide](https://developer.android.com/develop/background-work/services/aidl), and [ParcelFileDescriptor reference](https://developer.android.com/reference/android/os/ParcelFileDescriptor).

## Test the installed APK

Build the test APK as above and connect an authorized device or emulator through ADB. Run from the repository root. Results are written under `android/build/acceptance-*/`.

```sh
python3 scripts/test_android.py
```
