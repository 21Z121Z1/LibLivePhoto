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
cargo run --locked --manifest-path tools/xtask/Cargo.toml -- verify-extraction run --evidence evidence/local/verify-extraction
```

The [verification workflow](../.github/workflows/verify.yml) uploads the receipt and logs. It also runs the workspace on Rust 1.88, format and lint checks on stable Rust, portable SDK tests on Linux, macOS, and Windows, strict vendor-fixture tests, and a sanitizer campaign. The syntax checks, independent differential probes, and fuzz campaign place their reports under `evidence/local/`.

## Run Verify on demand

Pull requests and pushes to `main` run the complete Verify workflow for changes outside documentation and docs-tooling paths. Use GitHub Actions **Run workflow** or the GitHub CLI to select a branch and a suite.

```sh
gh workflow run verify.yml --ref BRANCH -f suite=extraction
gh workflow run verify.yml --ref BRANCH -f suite=portable-windows
```

Choose `all` for the full workflow. Choose `portable` for all three portable hosts, or select `portable-linux`, `portable-macos`, or `portable-windows` for one host. The other suite choices run one job each. A manual run has its own concurrency group for the selected suite.

Linux Portable saves dependency builds and the `xtask` target for later stable Linux runs. The extraction and fixture jobs can restore this shared cache. Jobs that override `CARGO_TARGET_DIR` keep it at `<workspace>/target/llp-custom-target`, so the same cache entry also restores their compiled dependencies while still proving a non-default target directory is honored. The fixture job checks the SHA-256 of each public file on every run, including after a cache restore.

## Run the core CI checks

Run these commands from the repository root. Use Cargo 1.90 or newer for the crate publication dry run, a C compiler for C ABI acceptance, FFmpeg and ffprobe for syntax checks, and curl to fetch fixtures.

```sh
cargo run --locked --manifest-path tools/xtask/Cargo.toml -- verify-crates
cargo run --locked --manifest-path tools/xtask/Cargo.toml -- external-consumer
cargo run --locked --manifest-path tools/xtask/Cargo.toml -- test-c-abi
cargo run --locked --manifest-path tools/xtask/Cargo.toml -- test-syntax-contracts
cargo run --locked --manifest-path tools/xtask/Cargo.toml -- test-google-differential-contract
cargo run --locked --manifest-path tools/xtask/Cargo.toml -- fixtures --fetch
```

The Google contract checks the pinned rejection policy. To also build and run the [C++ probe](../scripts/google_reference_probe.cc), provide `--reference-source DIR --reference-build DIR` with the pinned Google source and a Unix Makefiles build of `motion_photo_tests`. CI uses the portable policy check.

Host ZIP creation and acceptance use the [native SDK commands](NATIVE_SDK.md). They preserve Python's ZIP metadata, DEFLATE encoding, and per-platform notices.

## Platform checks

| Target | Checks |
| --- | --- |
| Java | `cargo run --locked --manifest-path tools/xtask/Cargo.toml -- test-java` builds the native library, compiles Java with `javac --release 8`, and runs `org.liblivephoto.NativeSmoke` on the demo. The recorded local run used OpenJDK 21.0.12.1. |
| Android | [Build and test the APK](../android/README.md#test-the-installed-apk). CI builds the AAR and tests the installed services on an API 35 x86_64 emulator. |
| Swift | [Build and test the adapter](../apple/README.md#simulator-tests). CI runs `swift test --package-path apple` and iOS Simulator acceptance. |
| WASM | [Build and test the web bindings](../web/README.md). CI uses `wasm32-unknown-unknown`, `wasm-bindgen-cli` 0.2.104, Node 24, and Chrome. |

The Android and Apple/web workflows recorded successful runs at `042a188`. The [research index](research.md) links earlier measurements and reference inputs. [Android run](https://github.com/21Z121Z1/LibLivePhoto/actions/runs/41029330060) · [Apple and web run](https://github.com/21Z121Z1/LibLivePhoto/actions/runs/41029330012)

## Writing verification notes

Use the ASD-STE100 Issue 9 principles for English documentation. Use one term per concept and define it before its first use. Use **must** for requirements and **should** for recommendations. Write short, active sentences with one technical purpose each.

Distinguish standard requirements, vendor behavior, observations, inferences, and hypotheses. Name the test and its environment. Identify the bytes, samples, or time values compared. Use the same evidence rules in Chinese.
