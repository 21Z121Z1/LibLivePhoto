# Java/JNI interface

[简体中文](README.zh-CN.md)

The experimental Java/JNI binding uses public Java 8 APIs. The Android file, path, and channel APIs require API 26+. Use a full JDK 21 and Rust to build from the repository root.

## Build and use

```sh
cargo build --locked -p liblivephoto-native
python3 scripts/package_java.py
```

Add `java/build/liblivephoto-java.jar` to the classpath. Set `-Dliblivephoto.native.path=/absolute/path/to/the/library` or put `livephoto_native` on the platform's library search path. From a source build, the native library is under `target/debug/`.

Compile the example against the JAR and run it from the source checkout:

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

## Inputs and operations

- `Input.bytes` snapshots the byte array after checking its size. `Input.path` opens and closes its own channel. With `Input.range(FileChannel, offset, length)`, the channel is borrowed from the caller's file or Android `ParcelFileDescriptor` adapter. Reads are bounded and positional. Keep the channel open throughout the operation and coordinate external writes.
- `NativeEngine` exposes parse, check, extract, build, metadata, and AGTM methods. `extractMetadata` copies full source blocks with a cumulative output limit and labels raw or coded content. `classifyMetadata` classifies a serialized collection.
- Use `Request` with `execute` for provider filters, independent parts, Apple pair identifiers, sidecar/drop policy, resource selection, track import/removal, and optimization. Requests follow the [shared JSON contract](../docs/NATIVE_SDK.md#requests-and-results).

## Output and limits

| Limit | Value |
| --- | --- |
| Combined input bytes | 128 MiB |
| Request JSON | Up to 1,048,576 UTF-16 code units in Java and 1 MiB encoded UTF-8 in JNI |
| LLP1 response | 320 MiB, with up to 4,096 files, 4,096 bytes per MIME/name field, and 256 MiB per file |
| JSON header | 64 MiB, with nesting depth 128, 1,048,576 values, and 1,024 characters per number |
| Inspection frame times | Up to 100,000 across tracks. Over-budget timing is reported as unavailable, with the original movie still extractable. |

`NativeResult` provides `success`, parsed `metadata`, and exact `headerJson`. Check operation fields such as `valid`, AGTM `samples`, blockers, and resource dispositions. The decoder rejects duplicate keys and malformed UTF-8. JSON numbers use `BigDecimal` and exact media times retain decimal strings.

Output files own raw bytes, MIME, name, and resource ID. `data()` gives a read-only buffer, `copyBytes()` makes a new array, and `writeNew` exclusively creates a new path. The caller controls file output. The JNI call returns managed data, with native panics reported as failures. Ownership rules for C callers are in the [C ABI reference](../docs/NATIVE_SDK.md#c-abi-and-llp1).

## Async calls and tests

`submit` runs on the caller's `Executor`. Progress reports actual bytes during reads and an indeterminate native phase. Cancellation stops queued work or reads, then discards late results when synchronous native work finishes. The completion or cancellation thread runs the callback.

Run `cargo run --locked --manifest-path tools/xtask/Cargo.toml -- test-java` with JDK 21 to compile with `--release 8` and exercise JNI on the host. The smoke test builds and checks an asset, reads bytes, paths, and descriptor ranges, compares extracted video bytes, and checks exact time, cancellation, and response lifetimes. See [Android service tests](../android/README.md#test-the-installed-apk) and the [project README](../README.md).
