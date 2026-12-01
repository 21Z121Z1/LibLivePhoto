# Native SDK integration

[简体中文](NATIVE_SDK.zh-CN.md)

Use `liblivephoto-interface` requests with the C ABI, Java/JNI, Swift, Android services, or the shared WASM export. These entry points process immutable input bytes and return an owned LLP1 response. The caller chooses where to write output. The CLI uses the same operations and handles file publication.

## Host archives

Build from the matching tagged checkout with Python 3.11+, a full JDK 21, and Rust. The test command below uses the Linux x86_64 archive. Substitute the archive name for your host on other platforms.

```sh
python3 scripts/package_native.py
python3 scripts/test_packaged_sdk.py dist/liblivephoto-linux-x86_64-sdk.zip
```

Archives include the CLI under `bin/`, shared and static libraries under `lib/`, `include/liblivephoto.h`, `java/liblivephoto-java.jar` (Java 8 bytecode), CLI and C ABI guides under `docs/`, source identity, file hashes, and notices for locked dependencies. CI tests extracted SDKs on Linux x86_64, macOS arm64, and Windows x86_64. The Java consumer compiles against the packaged JAR and loads the extracted release library. For versioned assets, see [Releases](https://github.com/21Z121Z1/LibLivePhoto/releases).

## C ABI and LLP1

Include `include/liblivephoto.h` from the archive or `native/include/liblivephoto.h` from source, and link `livephoto_native`.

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

- `llp_api_version()` returns `1`. `llp_process` takes UTF-8 request JSON and up to two immutable spans. Pass `NULL` only for empty spans. The caller supplies readable pointers for the duration of the synchronous call.
- The response handle and `llp_response_data` bytes belong to Rust. Copy data needed after `llp_response_free`, and free the live handle once with that function. The native crate owns pointer operations and JNI exports. Core, format, and shared interface crates forbid unsafe Rust.
- LLP1 starts with `LLP1`, a big-endian `u32` length and UTF-8 `{"success":...,"metadata":...}` header, then a big-endian `u32` file count. Each file contains a length-prefixed MIME and name, a big-endian `i64` resource ID (`-1` for none), and a length-prefixed raw payload. Every length is a big-endian `u32`.
- Source bytes are capped at 128 MiB combined, request JSON at 1 MiB, and responses at 320 MiB with at most 64 MiB of JSON and 4,096 files. Media times use a decimal-string `value` with integer `timescale`. Byte offsets in operation metadata use decimal strings.

## Requests and results

- `metadata` returns block extents, bounded raw views, declarations, and source verification. `extract-metadata` copies complete blocks by `blockIds` (CLI `--blocks`) under a separate cumulative output budget of 128 MiB. The `rawBlocksMayContainCodedItemsOrVendorVideo` flag identifies content that can include coded HEIF items or vendor video trailers. `classify-metadata` reads a serialized collection and resets `verifiedMotion` to `false`.
- `extract` lists missing optional XMP under `unavailable`. Check `success` and the operation metadata before using output files. Invalid checks return `success: false`.
- `conformance` takes one input and a `profile`. Use `heif-color-2025` for HEIF, `icc-structure-v4.4` for raw ICC, or `google-video-container-1.0` with ordered `trackIds` containing the primary and an optional secondary track. CLI `--tracks` and Java `new Request("conformance").option("profile", ...).tracks(...)` set the same fields. The report lists checked rules and `Violation`, `Unsupported`, and `Recommendation` issues. Use [Core integration](CORE_INTEGRATION.md) for profile rules.
- Track remuxing preserves encoded samples and exact time for supported self-contained layouts. Reports describe opt-in compaction and drops. Unknown reference-bearing layouts fail. See [CLI track operations](CLI.md#track-operations).

## Java, Android, and WASM

- For Java, add the JAR and set `-Dliblivephoto.native.path=/absolute/library`. The Java API accepts bytes, paths, and borrowed `FileChannel` ranges with positional reads. Cancellation stops queued work or reading and discards late results from synchronous Rust work. See [Java/JNI](../java/README.md).
- The Android AAR exposes four bound services, including an isolated metadata process. Binder carries small control messages and FD ranges, and the response travels through a pipe. Use in-app JNI for `conformance` and track remuxing. Build requirements, service limits and installed-APK tests are in [Android](../android/README.md).
- WASM exports `process_operation(requestJSON, primaryBytes, movieBytes)` from `web/dist/operation-pkg` for the browser and `web/dist/operation-node` for Node. It returns LLP1 bytes. The inspection UI uses a separate module. See [Web](../web/README.md).

## Apple static core

Install Xcode and the Rust targets `aarch64-apple-ios`, `aarch64-apple-ios-sim`, and `x86_64-apple-ios`.

```sh
python3 scripts/package_apple.py
python3 scripts/test_apple_simulator.py
```

`dist/apple/LibLivePhotoCore.xcframework` contains the iOS arm64 and arm64/x86_64 Simulator slices, headers, and notices. Link the host's slice, retain and export `llp_*` symbols, and use `RustCoreBridge(linkedCore: true)`. The Simulator harness links with `-force_load` and `-export_dynamic`. Hosts sign the final app. On macOS you can also load a local dylib with `RustCoreBridge(libraryURL:)`.

The harness compiles against the iOS SDK, links Rust, and runs parse, extract, AGTM, and error cases in a simulator it creates and removes. The shared 42-case syntax suite covers raw ICC, AAC declarations, compact sample tables, byte preservation, and exact time across the CLI, C, JNI, Swift and browser/Node WASM test entry points. Android runs those profile and remux cases through in-app JNI and exercises parse, build, extract, and AGTM over Binder. See [Apple](../apple/README.md), [syntax fixtures](../fixtures/syntax/README.md), and [device results](COMPATIBILITY.md#device-verification).
