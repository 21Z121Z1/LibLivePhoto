# Releasing LibLivePhoto

[简体中文](RELEASING.zh-CN.md)

The supported 0.1 interfaces are the Rust core and `llp`. Platform bindings are experimental. See the [0.1.x compatibility policy](../CHANGELOG.md#compatibility-policy).

## Install

To build the CLI from the GitHub release tag:

```sh
cargo install --git https://github.com/21Z121Z1/LibLivePhoto.git --tag v0.1.0 --locked liblivephoto-cli
llp version
```

For a version published on crates.io, add the dependency or install the CLI:

```toml
[dependencies]
liblivephoto = "0.1.0"
```

```sh
cargo install --locked liblivephoto-cli --version 0.1.0
llp version
```

Check the SHA-256 file for the host SDK archive before use. [Native SDK](NATIVE_SDK.md)

## Verify the candidate

Use Python 3.11+ and Cargo 1.90+ for workspace packaging and a Rust 1.88.0 toolchain for the minimum-version tests. Run these checks from a clean repository root:

```sh
cargo +1.88.0 test --locked --workspace --all-targets --all-features
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
python3 scripts/check_markdown_links.py
python3 scripts/check_translations.py
cargo run --locked --manifest-path tools/xtask/Cargo.toml -- verify-crates
```

`verify-crates` dry-runs workspace publication, extracts the six crate archives, and runs tests and examples, doctests, rustdoc, an external Rust converter, and CLI installation. Local dependency patches point to the extracted archives. Registry-only installation runs after registry publication. Use `--allow-dirty` for a working-tree check.

The package check compares the synthetic `tests/data` copies with the repository fixtures byte for byte. Original-corpus tests use opt-in inputs. Packages provide bilingual documentation and retain executable agent instructions and third-party notices in their original languages.

For a release candidate, require the Verify, Apple/Web, Android, and Docs push workflows on the candidate's exact `main` SHA. The Linux independent-reader setup has a five-minute deadline. Inspect failed mirror downloads before deciding whether to rerun the job. See [device results](COMPATIBILITY.md#device-verification) for device-specific coverage.

## Release workflows

For a manual draft, dispatch **Prepare release draft** on `main` with the full candidate SHA and the version without `v`. It checks CI for that SHA, verifies source and archive hashes, and creates a draft from the tested artifacts.

The one-time **Publish approved v0.1.0** workflow runs when its workflow file changes on `main` or by manual dispatch from `main`. It requires an unused version and tag. It waits for exact-candidate CI, prepares the tested artifacts, and combines the two `release-notes/v0.1.0` files.

1. With `CARGO_REGISTRY_TOKEN` configured, the publisher uploads the locked workspace to crates.io and verifies a registry-only Rust consumer and CLI installation. Without the secret, `registry-status.json` records `not_attempted`.
2. The publisher creates a draft with six Rust source archives, three host SDK archives, the experimental iOS XCFramework and Android AAR, SHA-256 files, and a source and asset manifest.
3. It downloads the uploaded assets, checks their hashes, and publishes the release and matching tag.

If a registry attempt uploads only some crates, check the registry and publish the missing packages from the same reviewed source. Published crate versions and Git tags retain their identities.
