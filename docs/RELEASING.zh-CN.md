# LibLivePhoto 发布流程

[English](RELEASING.md)

0.2 系列正式支持 Rust 核心和 `llp`。各平台绑定处于实验阶段。见 [0.2.x 兼容性约定](../CHANGELOG.zh-CN.md#兼容性约定)。

## 安装

从 GitHub 发布标签构建 CLI：

```sh
cargo install --git https://github.com/21Z121Z1/LibLivePhoto.git --tag v0.2.0 --locked liblivephoto-cli
llp version
```

使用已发布到 crates.io 的版本时，可添加依赖或安装 CLI：

```toml
[dependencies]
liblivephoto = "0.2.0"
```

```sh
cargo install --locked liblivephoto-cli --version 0.2.0
llp version
```

使用主机 SDK 压缩包前核对 SHA-256。见[原生 SDK](NATIVE_SDK.zh-CN.md)。

## 验证候选版本

工作区打包需要 Python 3.11+ 和 Cargo 1.90.0（与 CI 打包及 `PACKAGING_TOOLCHAIN` 一致；更新版 Cargo 的 dry-run 归档暂存路径不同），最低版本测试使用 Rust 1.88.0。以下命令在干净的仓库根目录执行：

```sh
cargo +1.88.0 test --locked --workspace --all-targets --all-features
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
python3 scripts/check_markdown_links.py
python3 scripts/check_translations.py
cargo +1.90.0 run --locked --manifest-path tools/xtask/Cargo.toml -- verify-crates
```

`verify-crates` 模拟发布工作区，解包六个 crate，再运行测试与示例、doctest、rustdoc、独立 Rust 转换程序和 CLI 安装。依赖覆盖指向解包后的源码。注册表发布后再单独验证纯注册表安装。检查尚未提交的改动时可用 `--allow-dirty`。

打包检查逐字节比较 `tests/data` 中的合成样本与仓库样本。原始样本测试由使用者显式提供输入。包内说明提供双语版本，代理操作说明和第三方许可保留原文。

候选版本须在 `main` 的同一 SHA 上通过 Verify、Apple/Web、Android 和 Docs 四组 push 工作流。Linux 上安装独立读取器限时五分钟，镜像下载出错时先看日志，再决定是否重跑。设备验证范围见[实机结果](COMPATIBILITY.zh-CN.md#实机验证)。

## 发布工作流

每次推送到 `main` 都会运行四组发布门禁工作流（`Verify`、`Apple/Web`、`Android` 和 `Docs`），不再对 push 事件做路径过滤，并且每个检出仓库的作业都会运行 `Verify exact checked-out head` 核对提交 SHA。拉取请求只对纯文档改动（Markdown 文件、`docs/`、agent 技能说明，以及 Docs 工作流自身的检查脚本和工作流文件）保留路径过滤；只要拉取请求改动其他任意文件，四组工作流仍会全部运行。每个作业都设置显式的 `timeout-minutes`。候选版本的 exact-main push CI 指其最终 `main` SHA 上的 push 运行，手动 `workflow_dispatch` 不能替代。一次性的 **Publish approved v0.1.0** push 触发工作流已删除：推送 `main` 不再创建、修改或公开发布 GitHub Release，也不会上传 crates。

### 建立或恢复草稿

在 `main` 上手动触发 **Prepare release draft**（仅 `workflow_dispatch`），传入完整的 40 位候选提交 SHA 以及不带 `v` 的 `version`（没有默认版本号），版本号必须与所有可发布工作区 crate 的版本一致。工作流检出 `inputs.commit`，核对 `git rev-parse HEAD` 等于 `inputs.commit`，依次运行 `scripts/prepare_release.py` 和 `scripts/publish_release.py --mode draft`。维护者也可以在该提交的干净本地检出上运行完全相同的命令：

```sh
python3 scripts/prepare_release.py \
  --sha "<full-main-sha>" \
  --version "X.Y.Z" \
  --repo "21Z121Z1/LibLivePhoto" \
  --allow-existing-draft \
  --wait-seconds 2400
python3 scripts/publish_release.py \
  --mode draft \
  --sha "<full-main-sha>" \
  --version "X.Y.Z" \
  --repo "21Z121Z1/LibLivePhoto"
```

`prepare_release.py` 写入 `dist/release/<version>/`（`publish_release.py` 可用 `--directory` 指定目录），并要求远端 `main`、干净的本地检出和 `--sha` 三者一致。不带 `--allow-existing-draft` 时，只要 `v<version>` 标签或 Release 已存在就拒绝。GitHub 在草稿 Release 公开发布前不会创建 git 标签 ref，且草稿只出现在 Release 列表接口中（草稿状态下 `GET /releases/tags/{tag}` 返回 404），因此带上 `--allow-existing-draft`（工作流默认如此）后，只允许这些情形：标签和 Release 都不存在；或者存在草稿，且其标签 ref（如有）解析到候选提交 SHA，或者尚无标签 ref 但其 `target_commitish` 记录的就是候选提交 SHA。孤立标签、无标签 Release、非草稿 Release、指向其他提交的标签、`tag_name` 被规范化为 `untagged-<hash>` 的草稿，以及除 404 以外的 HTTP 错误都会被拒绝。

候选版本 CI 检查要求 Verify、Apple/Web、Android 和 Docs 四组工作流在该 SHA 上均有 `main` 的 `push` 运行（每个工作流最新一次运行必须成功），作业列表非空且 `total_count <= 100`，每个作业 `conclusion == "success"`；跳过、取消或中立状态一律判失败。`prepare_release.py` 下载 CI 构建的 `.crate` 归档、三个主机 SDK、实验性 XCFramework 和 AAR，核对内嵌源码身份与 SHA-256 哈希，对照可发布工作区清单核对归档集合，从 `release-notes/v<version>.md` 和 `release-notes/v<version>.zh-CN.md` 生成双语文案，写出 `release-manifest.json` 以及所有资产（含清单本身）的 `.sha256` 文件。

`publish_release.py --mode draft` 从不传 `--draft=false`，从不设置 `--latest`，也绝不上传 crates.io。它先校验本地已准备资产与清单哈希，若草稿不存在则创建（拒绝挂到指向其他提交的标签上），若已存在则在重新读取确认仍为草稿后才更新；上传时带 `--clobber`，删除远端多余资产，只通过 `PATCH /releases/{id}` 更新说明正文且始终显式重发 `tag_name`（PATCH 省略 `tag_name` 时 GitHub 会把草稿的 `tag_name` 改写为 `untagged-<hash>` slug，导致按标签调用的 `gh release` 命令全部失效；脚本使用 REST PATCH 而非旧版 `gh` 不支持的 `gh release edit`），随后把全部资产下载到全新目录，逐一核对文件名集合与 SHA-256。GitHub 工作流还会把 `draft-verification.json`、`notes.md` 和 `release-manifest.json` 上传为 `release-draft-evidence-<version>` 构建产物供审阅。是否公开发布由维护者在 GitHub 页面审阅后手动决定。

### 发布并验证 crates

crates 由维护者在候选提交的干净本地检出上单独发布，时机是在 GitHub 上对应的草稿 Release 已存在之后、草稿公开发布之前。先安装与 CI 打包一致的 `1.90.0` 工具链，配置 `CARGO_REGISTRY_TOKEN`（或者使用已有的 `cargo login` 登录态，脚本会把 `~/.cargo/credentials.toml` 私有复制到隔离的 `CARGO_HOME`），然后执行：

```sh
rustup toolchain install 1.90.0 --profile minimal
python3 scripts/publish_release.py \
  --mode registry \
  --sha "<full-main-sha>" \
  --version "X.Y.Z" \
  --repo "21Z121Z1/LibLivePhoto" \
  --upload-crates
```

注册表模式强制执行以下规则：

1. 在上传任何内容之前，先用 Rust 1.90.0 在隔离的 target 目录运行 `cargo publish --workspace --dry-run --locked`，把六个 `.crate` 的 SHA-256 与 CI 验证过的 `release-manifest.json` 逐一比较。只要有任何差异，在任何上传发生前立即停止。
2. 按工作区内部依赖拓扑顺序处理。已在 crates.io 存在的版本，只有在未 yanked、API 校验和与下载的 `.crate` 实际 SHA-256 都与 CI 归档一致时才跳过；只要哈希不符就立即停止。
3. 对缺失的 crate 执行 `cargo publish -p <name> --locked`，随后轮询注册表 API 和归档字节，直到该确切版本与校验和可见后才处理依赖它的后续 crate。重试只在重新确认注册表上仍不存在该版本后进行，且只针对索引传播延迟或瞬时 HTTP/网络错误；确定性错误立即失败。若上传请求在服务端已接收后客户端才失败，随后的注册表核查会发现它已存在，避免重复发布。
4. 六个 crate 全部在 crates.io 核对通过后，运行 `verify_registry.py`：核对注册表校验和，在不含凭证、无本地 patch 配置的空 `CARGO_HOME` 中构建外部 Rust 调用方，确认每个 `liblivephoto*` 依赖都来自 `registry+https://github.com/rust-lang/crates.io-index` 的精确版本，执行 `cargo install --locked liblivephoto-cli`，并在仓库样本上核对 `version`、`parse`、`check` 以及字节完全一致的 `extract`。
5. 只有上述验证全部通过后，才把 `registry-status.json`（`status: "published_and_verified"`）和 `registry-verification.json` 连同 `.sha256` 文件写入 `dist/release/<version>/assets/`，更新 `release-manifest.json` 及其 sidecar 与 `notes.md` 的分发说明段，并且只同步那个仍保持草稿状态且指向同一提交的草稿，再次下载全部资产做哈希复核。上传或调用方验证中途失败时，脚本在改动 GitHub 草稿、写出通过的 `registry-verification.json` 之前就以非零退出码中止。

省略 `--upload-crates` 时只执行纯只读的注册表状态查询并打印 JSON（`not_attempted`、`partial` 或 `all_present`）；它不上传 crate、不运行 Cargo 构建，也不修改本地已准备资产或 GitHub Release。

如果上传中途停止，先排除原因，再从同一份干净的候选版本检出重跑同一条 `--mode registry ... --upload-crates` 命令。已通过校验和核对的已发布 crate 会跳过，只补发缺失的包。crates.io 版本不可覆盖：若注册表已有版本的归档字节不同，应当准备新的版本号与对应发布说明，而不是尝试替换。

纯状态与失败恢复逻辑由 `python3 scripts/test_release.py` 覆盖。真实端到端稀疏注册表测试（`python3 scripts/test_local_sparse_publish.py`）也在 `sparse-publish-e2e` CI 作业中运行：它只在 `127.0.0.1` 上启动稀疏注册表，证明上传前隔离的外部消费者无法解析未发布包、部分失败后仅已发布前缀可被消费者解析，验证注入的 HTTP 500 立即中止且不做外层重试，验证第二次运行跳过已发布且哈希一致的包并只补发缺失包、第三次运行零上传 PUT 空跑，验证 preflight 归档哈希等于实际上传的 `.crate` 哈希，拒绝任何工作区包的上游代理请求，并运行 `verify_registry.py` 验证外部调用方和 CLI 安装（由本地服务器日志证明 LibLivePhoto 包的下载只来自本地注册表）。它绝不会向 crates.io 上传任何内容。
