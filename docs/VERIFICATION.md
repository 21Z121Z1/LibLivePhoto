# Verification

[简体中文](VERIFICATION.zh-CN.md)

Rust 1.88 is the minimum declared in the [workspace manifest](../Cargo.toml). See [Releasing](RELEASING.md) for package and release checks, and [Compatibility](COMPATIBILITY.md#device-verification) for physical-device results.

## Check the demo files

Run from the repository root with fresh output directories. The [demo provenance](../web/public/demo/provenance.json) records the generated media and its CC0-1.0 license.

```sh
cargo build --locked -p liblivephoto-cli
./target/debug/llp version
./target/debug/llp extract web/public/demo/motion-photo.jpg --video --out llp-demo-extracted
cmp web/public/demo/motion.mp4 llp-demo-extracted/resource-1.mp4
./target/debug/llp build web/public/demo/cover.jpg --movie web/public/demo/motion.mp4 --time 13/16 --target google-jpeg --out llp-demo-built
./target/debug/llp check llp-demo-built/assetMP.jpg
```

The Android fixture contains four resources and one video track. Its photo time is `812500/1000000`. Extraction yields the original 19,670-byte movie. The Google JPEG build keeps the encoded video and rewrites still-container metadata. The `ResourceRanges`, `StillContainer`, `MotionContainer`, and `Tracks` checks cover the output layout. See the [CLI reference](CLI.md) for result fields.

The same timed source is rejected by the Samsung target with `SEF target has no supported exact presentation-time mapping; use Android or PreserveSource`. See [the Samsung format rules](FORMAT_SUPPORT.md#motion-photo-layouts).

## Run the extraction checks

Choose a new evidence directory. The driver builds `llp`, records the checked-out commit and binary hash, and runs the ownership, core, bridge, interface, and CLI tests. It replays [response limits](bounded-extraction.md) and earlier aggregate-budget fixes. The checks record exit codes and log hashes before cleaning their scratch workspace.

```sh
python3 scripts/verify_extraction.py run --evidence evidence/local/verify-extraction
```

The [verification workflow](../.github/workflows/verify.yml) uploads the receipt and logs. It also runs the workspace on Rust 1.88, format and lint checks on stable Rust, portable SDK tests on Linux, macOS, and Windows, strict vendor-fixture tests, and a sanitizer campaign. The syntax, differential, and fuzz scripts place their own reports under `evidence/local/`.

## Platform checks

| Target | Checks |
| --- | --- |
| Java | `python3 scripts/test_java.py` builds the native library, compiles Java with `javac --release 8`, and runs `org.liblivephoto.NativeSmoke` on the demo. The recorded local run used OpenJDK 21.0.12.1. |
| Android | [Build and test the APK](../android/README.md#test-the-installed-apk). CI builds the AAR and tests the installed services on an API 35 x86_64 emulator. |
| Swift | [Build and test the adapter](../apple/README.md#simulator-tests). CI runs `swift test --package-path apple` and iOS Simulator acceptance. |
| WASM | [Build and test the web bindings](../web/README.md). CI uses `wasm32-unknown-unknown`, `wasm-bindgen-cli` 0.2.104, Node 24, and Chrome. |

The Android and Apple/web workflows recorded successful runs at `042a188`. The [research index](research.md) links earlier measurements and reference inputs. [Android run](https://github.com/21Z121Z1/LibLivePhoto/actions/runs/41029330060) · [Apple and web run](https://github.com/21Z121Z1/LibLivePhoto/actions/runs/41029330012)

## Writing verification notes

Use the ASD-STE100 Issue 9 principles for English documentation. Use one term per concept and define it before its first use. Use **must** for requirements and **should** for recommendations. Write short, active sentences with one technical purpose each.

Distinguish standard requirements, vendor behavior, observations, inferences, and hypotheses. Name the test and its environment. Identify the bytes, samples, or time values compared. Use the same evidence rules in Chinese.
