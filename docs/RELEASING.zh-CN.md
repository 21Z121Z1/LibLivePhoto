# LibLivePhoto 发布流程

[English](RELEASING.md)

0.1 系列正式支持 Rust 核心和 `llp`。各平台绑定处于实验阶段。见 [0.1.x 兼容性约定](../CHANGELOG.zh-CN.md#兼容性约定)。

## 安装

从 GitHub 发布标签构建 CLI：

```sh
cargo install --git https://github.com/21Z121Z1/LibLivePhoto.git --tag v0.1.0 --locked liblivephoto-cli
llp version
```

使用已发布到 crates.io 的版本时，可添加依赖或安装 CLI：

```toml
[dependencies]
liblivephoto = "0.1.0"
```

```sh
cargo install --locked liblivephoto-cli --version 0.1.0
llp version
```

使用主机 SDK 压缩包前核对 SHA-256。见[原生 SDK](NATIVE_SDK.zh-CN.md)。

## 验证候选版本

工作区打包需要 Python 3.11+ 和 Cargo 1.90+，最低版本测试使用 Rust 1.88.0。以下命令在干净的仓库根目录执行：

```sh
cargo +1.88.0 test --locked --workspace --all-targets --all-features
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
python3 scripts/check_markdown_links.py
python3 scripts/check_translations.py
cargo run --locked --manifest-path tools/xtask/Cargo.toml -- verify-crates
```

`verify-crates` 模拟发布工作区，解包六个 crate，再运行测试与示例、doctest、rustdoc、独立 Rust 转换程序和 CLI 安装。依赖覆盖指向解包后的源码。注册表发布后再单独验证纯注册表安装。检查尚未提交的改动时可用 `--allow-dirty`。

打包检查逐字节比较 `tests/data` 中的合成样本与仓库样本。原始样本测试由使用者显式提供输入。包内说明提供双语版本，代理操作说明和第三方许可保留原文。

候选版本须在 `main` 的同一 SHA 上通过 Verify、Apple/Web、Android 和 Docs 四组 push 工作流。Linux 上安装独立读取器限时五分钟，镜像下载出错时先看日志，再决定是否重跑。设备验证范围见[实机结果](COMPATIBILITY.zh-CN.md#实机验证)。

## 发布工作流

若要建立草稿，从 `main` 手动运行 **Prepare release draft**，传入候选提交的完整 SHA 和不带 `v` 的版本号。工作流检查该 SHA 的 CI 结果，核对源码和归档哈希，再用已测试的产物建立草稿。

**Publish approved v0.1.0** 专用于 0.1.0，它在 `main` 上的对应工作流文件改动时运行，也可从 `main` 手动触发。它要求版本号和标签尚未使用，等待候选提交的 CI，整理已测试的归档，并合并两份 `release-notes/v0.1.0`。

1. 配置 `CARGO_REGISTRY_TOKEN` 时，将锁定的工作区发布到 crates.io，验证仅从注册表安装的 Rust 调用方和 CLI。未配置时，`registry-status.json` 记录 `not_attempted`。
2. 发布程序创建草稿，包含六个 Rust 源码归档、三个主机 SDK 压缩包、实验性 iOS XCFramework 和 Android AAR，以及 SHA-256 文件和源码与产物清单。
3. 下载已上传的产物逐一校验哈希，再公开发布和对应标签。

若只有部分 crate 上传成功，先检查注册表，再从同一份经过审阅的源码发布缺少的包。已发布的 crate 版本和 Git 标签保持原有标识。
