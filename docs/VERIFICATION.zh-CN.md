# 验证

[English](VERIFICATION.md)

[工作区清单](../Cargo.toml)声明的最低 Rust 版本是 1.88。打包和发布检查见[发布流程](RELEASING.zh-CN.md)，实机结果见[兼容性](COMPATIBILITY.zh-CN.md#实机验证)。

## 检查演示文件

在仓库根目录运行，使用尚不存在的输出目录。[演示素材来源](../web/public/demo/provenance.json)记录了生成方式和 CC0-1.0 许可。

```sh
cargo build --locked -p liblivephoto-cli
./target/debug/llp version
./target/debug/llp extract web/public/demo/motion-photo.jpg --video --out llp-demo-extracted
cmp web/public/demo/motion.mp4 llp-demo-extracted/resource-1.mp4
./target/debug/llp build web/public/demo/cover.jpg --movie web/public/demo/motion.mp4 --time 13/16 --target google-jpeg --out llp-demo-built
./target/debug/llp check llp-demo-built/assetMP.jpg
```

Android 样本含 4 项资源和 1 条视频轨道，照片时间为 `812500/1000000`。提取结果是原始的 19,670 字节影片。构建 Google JPEG 时保留编码视频，改写静图容器的元数据。`ResourceRanges`、`StillContainer`、`MotionContainer` 和 `Tracks` 检查输出结构。结果字段见 [CLI 参考](CLI.zh-CN.md)。

同一份带时间的输入会被三星目标拒绝，返回 `SEF target has no supported exact presentation-time mapping; use Android or PreserveSource`。见[三星格式规则](FORMAT_SUPPORT.zh-CN.md#动态照片布局)。

## 运行提取检查

指定一个新的证据目录。验证工具构建 `llp`，记录检出提交和二进制哈希，执行进程归属、核心库、桥接层、共享接口和 CLI 测试，并重放[响应限额](bounded-extraction.zh-CN.md)和已有的累计限额修复。清理临时工作区前会记录退出码与日志哈希。

```sh
cargo run --locked --manifest-path tools/xtask/Cargo.toml -- verify-extraction run --evidence evidence/local/verify-extraction
```

[验证工作流](../.github/workflows/verify.yml)上传回执和日志。它还在 Rust 1.88 上测试工作区，在稳定版 Rust 上检查格式与 lint，在 Linux、macOS 和 Windows 上验证 SDK，并运行严格的厂商样本测试和 sanitizer 检查。语法检查、独立差分探针和模糊测试将报告各自写入 `evidence/local/`。

## 按需运行 Verify

PR 和推送到 `main` 的、除纯文档及文档工具路径以外的改动会运行完整 Verify 工作流。可在 GitHub Actions 的 **Run workflow** 或 GitHub CLI 中选择分支和检查套件。

```sh
gh workflow run verify.yml --ref BRANCH -f suite=extraction
gh workflow run verify.yml --ref BRANCH -f suite=portable-windows
```

选择 `all` 运行完整工作流，选择 `portable` 检查三个主机平台，或用 `portable-linux`、`portable-macos`、`portable-windows` 检查指定平台。其余选项各运行一个作业。手动运行按所选套件使用独立的并发组。

Linux Portable 缓存依赖构建产物和 `xtask` 的 target 目录，供后续使用稳定版 Rust 的 Linux 作业恢复。提取和样本作业均可恢复这份共享缓存。覆盖 `CARGO_TARGET_DIR` 的作业把它设在 `<workspace>/target/llp-custom-target`，因此同一份缓存也会恢复它们编译的依赖，同时仍能验证非默认 target 目录被正确遵循。样本作业每次都检查全部公开文件的 SHA-256，恢复缓存后也执行检查。

## 运行核心 CI 检查

在仓库根目录运行。模拟发布 crate 需要 Cargo 1.90 或更新版本，C ABI 验收需要 C 编译器，语法检查需要 FFmpeg 和 ffprobe，下载样本需要 curl。

```sh
cargo run --locked --manifest-path tools/xtask/Cargo.toml -- verify-crates
cargo run --locked --manifest-path tools/xtask/Cargo.toml -- external-consumer
cargo run --locked --manifest-path tools/xtask/Cargo.toml -- test-c-abi
cargo run --locked --manifest-path tools/xtask/Cargo.toml -- test-syntax-contracts
cargo run --locked --manifest-path tools/xtask/Cargo.toml -- test-google-differential-contract
cargo run --locked --manifest-path tools/xtask/Cargo.toml -- fixtures --fetch
```

Google 契约检查固定的拒绝规则。如需同时编译并运行 [C++ 探针](../scripts/google_reference_probe.cc)，请用 `--reference-source DIR --reference-build DIR` 指定固定版本的 Google 源码和用 Unix Makefiles 构建的 `motion_photo_tests`。CI 运行跨平台规则检查。

主机 ZIP 的创建和验收沿用[原生 SDK 命令](NATIVE_SDK.zh-CN.md)，以保留 Python 的 ZIP 元数据、DEFLATE 编码和平台许可声明。

## 平台检查

| 目标 | 检查 |
| --- | --- |
| Java | `cargo run --locked --manifest-path tools/xtask/Cargo.toml -- test-java` 构建原生库，用 `javac --release 8` 编译 Java，再用演示文件运行 `org.liblivephoto.NativeSmoke`。已记录的本地运行使用 OpenJDK 21.0.12.1。 |
| Android | [构建并测试 APK](../android/README.zh-CN.md#安装-apk-后测试)。CI 构建 AAR，在 API 35 x86_64 模拟器上验证安装后的服务。 |
| Swift | [构建并测试适配层](../apple/README.zh-CN.md#模拟器测试)。CI 运行 `swift test --package-path apple` 和 iOS 模拟器验收。 |
| WASM | [构建并测试 Web 绑定](../web/README.zh-CN.md)。CI 使用 `wasm32-unknown-unknown`、`wasm-bindgen-cli` 0.2.104、Node 24 和 Chrome。 |

提交 `042a188` 的 Android 与 Apple/Web 工作流均有成功记录。[研究索引](research.zh-CN.md)收录以往的测量和参考输入。[Android 运行记录](https://github.com/21Z121Z1/LibLivePhoto/actions/runs/41029330060) · [Apple 与 Web 运行记录](https://github.com/21Z121Z1/LibLivePhoto/actions/runs/41029330012)

## 撰写验证记录

英文说明采用 ASD-STE100 Issue 9 的写作原则。一个概念使用一个术语，首次使用前先定义。要求用 **must**，建议用 **should**。用简短的主动句，每句交代一件技术事项。

区分标准要求、厂商行为、观测、推断和假设。记录测试名称与运行环境，具体说明比较的字节、样本或时间值。中文说明遵循同样的证据口径。
