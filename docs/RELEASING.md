# Releasing LibLivePhoto

[简体中文](RELEASING.zh-CN.md)

The supported 0.2 interfaces are the Rust core and `llp`. Platform bindings are experimental. See the [0.2.x compatibility policy](../CHANGELOG.md#compatibility-policy).

## Install

To build the CLI from the GitHub release tag:

```sh
cargo install --git https://github.com/21Z121Z1/LibLivePhoto.git --tag v0.2.0 --locked liblivephoto-cli
llp version
```

For a version published on crates.io, add the dependency or install the CLI:

```toml
[dependencies]
liblivephoto = "0.2.0"
```

```sh
cargo install --locked liblivephoto-cli --version 0.2.0
llp version
```

Check the SHA-256 file for the host SDK archive before use. [Native SDK](NATIVE_SDK.md)

## Verify the candidate

Use Python 3.11+ and Cargo 1.90.0 (matching CI packaging and `PACKAGING_TOOLCHAIN`; newer Cargo dry-run staging paths differ) for workspace packaging and a Rust 1.88.0 toolchain for the minimum-version tests. Run these checks from a clean repository root:

```sh
cargo +1.88.0 test --locked --workspace --all-targets --all-features
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
python3 scripts/check_markdown_links.py
python3 scripts/check_translations.py
cargo +1.90.0 run --locked --manifest-path tools/xtask/Cargo.toml -- verify-crates
```

`verify-crates` dry-runs workspace publication, extracts the six crate archives, and runs tests and examples, doctests, rustdoc, an external Rust converter, and CLI installation. Local dependency patches point to the extracted archives. Registry-only installation runs after registry publication. Use `--allow-dirty` for a working-tree check.

The package check compares the synthetic `tests/data` copies with the repository fixtures byte for byte. Original-corpus tests use opt-in inputs. Packages provide bilingual documentation and retain executable agent instructions and third-party notices in their original languages.

For a release candidate, require the Verify, Apple/Web, Android, and Docs push workflows on the candidate's exact `main` SHA. The Linux independent-reader setup has a five-minute deadline. Inspect failed mirror downloads before deciding whether to rerun the job. See [device results](COMPATIBILITY.md#device-verification) for device-specific coverage.

## Release workflows

Every push to `main` runs all four release-gate workflows (`Verify`, `Apple/Web`, `Android`, and `Docs`) without push path filters, and every job that checks out the repository runs `Verify exact checked-out head`. Pull requests keep path filters only for documentation-only changes (Markdown files, `docs/`, agent skill documentation, and the docs workflow's own check scripts and workflow file); a pull request that touches any other file runs all four workflows. Every job sets an explicit `timeout-minutes`. Exact-main push CI for a release candidate is the push runs on its final `main` SHA; a manual `workflow_dispatch` run is not a substitute. The one-time **Publish approved v0.1.0** push-triggered workflow has been removed: no push to `main` creates, modifies, or publishes a GitHub release or uploads crates.

### Creating or resuming a draft

Dispatch **Prepare release draft** (`workflow_dispatch` only) on `main` with the full 40-character candidate commit SHA and `version` without `v` (there is no default version). The version must equal every publishable workspace crate version. The workflow checks out `inputs.commit`, verifies `git rev-parse HEAD` equals `inputs.commit`, and runs `scripts/prepare_release.py` followed by `scripts/publish_release.py --mode draft`. The exact same commands can be run by a maintainer on a clean local checkout at that commit:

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

`prepare_release.py` writes to `dist/release/<version>/` (or `--directory` for `publish_release.py`) and requires `main`, the clean checkout, and `--sha` to be identical. Without `--allow-existing-draft`, any existing tag or release for `v<version>` is refused. GitHub creates no git tag ref for a draft release until it is published and exposes drafts only through the release list endpoint (`GET /releases/tags/{tag}` returns 404 while the release is a draft), so with `--allow-existing-draft` (used by the workflow), recovery is allowed only when neither tag nor release exists yet, or when a draft exists whose tag ref (if present) resolves to the candidate commit, or that has no tag ref yet and whose `target_commitish` records the candidate commit. Orphan tags, releases without tags, non-draft releases, tags at other commits, drafts whose `tag_name` was normalized to an `untagged-<hash>` slug, and HTTP errors other than 404 are all refused.

Candidate CI checks require exact-main `push` runs of Verify, Apple/Web, Android, and Docs on that SHA (latest run per workflow must succeed), non-empty job lists with `total_count <= 100`, and every job `conclusion == "success"`; skipped, cancelled, or neutral jobs fail the check. `prepare_release.py` downloads the CI-built `.crate` archives, three host SDKs, experimental XCFramework and AAR, verifies embedded source identity and SHA-256 hashes, verifies the archive inventory against the publishable workspace manifests, writes bilingual notes from `release-notes/v<version>.md` and `release-notes/v<version>.zh-CN.md`, and writes `release-manifest.json` with `.sha256` files for all assets including the manifest itself.

`publish_release.py --mode draft` never passes `--draft=false`, never sets `--latest`, and never uploads to crates.io. It validates local prepared assets and manifest hashes, creates the draft if absent (refusing to attach to a tag pointing to another commit) or updates the matching existing draft only after re-reading it as a draft, uploads with `--clobber`, deletes stale remote assets not in the local inventory, updates the notes body only through `PATCH /releases/{id}` that always resends `tag_name` (GitHub rewrites a draft's `tag_name` to its `untagged-<hash>` slug when a PATCH omits it, which breaks tag-based `gh release` commands; `publish_release.py` instead of `gh release edit`, which older `gh` releases lack), then downloads all assets into a fresh directory and checks exact file inventory and SHA-256 values. The GitHub workflow also uploads `draft-verification.json`, `notes.md`, and `release-manifest.json` as the `release-draft-evidence-<version>` artifact. A maintainer publishes the GitHub release manually on GitHub after review.

### Publishing and verifying crates

Crates are published separately by a maintainer from a clean local checkout at the exact candidate commit, **after** the matching GitHub draft release exists on GitHub and **before** publishing that draft. Install the `1.90.0` toolchain used by CI packaging, set `CARGO_REGISTRY_TOKEN` (or use an existing `cargo login` session in `~/.cargo/credentials.toml`, which is copied privately into an isolated `CARGO_HOME`), and run:

```sh
rustup toolchain install 1.90.0 --profile minimal
python3 scripts/publish_release.py \
  --mode registry \
  --sha "<full-main-sha>" \
  --version "X.Y.Z" \
  --repo "21Z121Z1/LibLivePhoto" \
  --upload-crates
```

The registry mode enforces:

1. Before uploading anything, it runs `cargo publish --workspace --dry-run --locked` with Rust 1.90.0 into an isolated target directory and compares all six `.crate` SHA-256 values against the CI-verified `release-manifest.json`. Any difference stops the run before any upload.
2. Crates are visited in workspace dependency order. A crate version already on crates.io is skipped only when it is not yanked and both the API checksum and downloaded `.crate` SHA-256 match the CI archive; a mismatch stops the script immediately.
3. For each missing crate it runs `cargo publish -p <name> --locked` and polls the registry API and archive bytes until that exact version and checksum are visible before moving to dependents. Retries only happen after re-checking that the version is still absent on the registry, and only for index-propagation or transient HTTP/network errors; deterministic errors stop immediately. If an upload request fails after the server accepted it, the subsequent registry check finds it and avoids publishing twice.
4. After all six crates are verified on crates.io, `verify_registry.py` checks their registry checksums, builds an external Rust consumer in an empty `CARGO_HOME` with no credentials and no local patch configuration, confirms each `liblivephoto*` dependency comes from `registry+https://github.com/rust-lang/crates.io-index` at the exact version, runs `cargo install --locked liblivephoto-cli`, and checks `version`, `parse`, `check`, and byte-identical `extract` on repository fixtures.
5. Only after that verification passes does it write `registry-status.json` (`status: "published_and_verified"`) and `registry-verification.json` into `dist/release/<version>/assets/` with `.sha256` files, update `release-manifest.json` and its sidecar and the distribution section of `notes.md`, and sync only the still-open matching draft, downloading all assets again for verification. Any failure during upload or consumer verification aborts with a non-zero exit before touching the GitHub draft or writing a passing `registry-verification.json`.

Omitting `--upload-crates` performs a pure read-only registry status check and prints JSON (`not_attempted`, `partial`, or `all_present`); it never uploads crates, never runs Cargo builds, and modifies neither local prepared assets nor GitHub releases.

If an upload stops partway, resolve the cause and re-run the same `--mode registry ... --upload-crates` command from the same clean candidate checkout. Checksum-verified crates already on crates.io are skipped and only missing crates are published. crates.io versions are immutable: if a published version has different bytes, prepare a new version number with new release notes rather than attempting to replace it.

Both the pure status logic and the failure/recovery rules are tested by `python3 scripts/test_release.py`. The real end-to-end sparse-registry test (`python3 scripts/test_local_sparse_publish.py`) also runs in the `sparse-publish-e2e` CI job of `verify.yml`: it binds a sparse registry to `127.0.0.1` only, proves unpublished crates do not resolve for an isolated consumer before upload and that exactly the published prefix resolves after a partial failure, verifies an injected HTTP 500 aborts immediately without outer retries, proves a second run resumes by skipping matching published crates and a third run performs zero upload PUTs, verifies preflight hashes equal the uploaded `.crate` hashes, refuses any upstream proxying of workspace crates, and runs `verify_registry.py` with consumer and CLI downloads proven by the loopback server log to come only from the local registry. It never uploads anything to crates.io.
