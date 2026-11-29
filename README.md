# LibLivePhoto

LibLivePhoto is a portable Rust library for related still, video and auxiliary
resources. It parses bytes, exposes resource and track facts, extracts resources,
validates supported structures, and plans explicit format conversions.

```rust
use liblivephoto::{Input, MotionPhoto, ParseOptions};

fn extract_motion(input: &[u8]) -> Result<Vec<u8>, liblivephoto::MotionPhotoReadError> {
    let photo = MotionPhoto::parse(Input::SingleFile(input), ParseOptions::compatible())?;
    let mut motion = Vec::new();
    photo.extract(photo.motion_video(), &mut motion)?;
    Ok(motion)
}
```

Use `Input::ApplePair` for an original Apple pair. Use `Input::Parts` for an
association supplied by the caller. Filenames do not establish pairing.

`photo.plan(target, policy)` reports resources that the target cannot express.
The default policy rejects unmapped resources. `PreserveSidecars` retains their
exact bytes outside the target graph. `DropExplicitly` reports each permitted
drop. `execute()` returns bytes and a report. `execute_to()` writes to caller-owned
sinks. Neither method chooses filesystem paths or publishes files.

The default library has no XDRemux, Apple framework, codec or image processing
dependency. `liblivephoto-format` provides the small shared binary-format boundary.
The optional `xdremux-compat` module is an unstable migration interface.

A thin CLI is available without XDRemux. Rust **1.96 or newer** is the supported
minimum. From this implementation checkout:

```sh
cargo install --locked --path crates/liblivephoto-cli
liblivephoto inspect source.jpg
liblivephoto plan source.jpg --target apple --pair-id CALLER-UNIQUE-ID --unmapped sidecars
liblivephoto convert source.jpg --target apple --pair-id CALLER-UNIQUE-ID --unmapped sidecars --output new-output
liblivephoto extract new-output/resource-0.jpg --movie new-output/resource-1.mov --output extracted
```

Use an identifier unique to the output asset. All output directories must be new.
CLI responses use JSON schema version 1. Errors go to stderr with exit code 2;
blocked conversions include the preflight report. The CLI also provides `validate`,
`index`, `extract-range`, `bundle-pack`, `bundle-inspect`, `bundle-restore`,
`bundle-convert` and `case-check`. Run `liblivephoto --help` for arguments.

The library dependency for a sibling Rust workspace is:

```toml
[dependencies]
liblivephoto = { path = "../LibLivePhoto/crates/liblivephoto" }
```

Version 0.1.0 is a release candidate in this checkout. These instructions do not
assert that it is published on crates.io or merged into the remote default branch.
See [release preparation](RELEASING.md) and [changes](CHANGELOG.md).

`plan_with_options` adds explicit bounded time rounding and media-header policies.
The default time policy remains exact. `ResourceBundle` stores original sources,
their resource graph, hashes and optional conversion outputs. `parse_resources`
re-imports caller-associated auxiliary resources. See [API contracts](API.md).

The Python package is a separate subprocess adapter for the CLI JSON contract:

```sh
python -m pip install ./bindings/python
```

```python
from liblivephoto_bridge import Client
client = Client("liblivephoto")
plan = client.plan("source.jpg", "apple", pair_id="CALLER-UNIQUE-ID", unmapped="sidecars")
result = client.convert("source.jpg", "apple", "new-output", pair_id="CALLER-UNIQUE-ID", unmapped="sidecars")
```

This adapter does not load native code into Python. It requires the installed CLI.
The existing Rust `convert` example remains available for API-level integration.

Read [format support](FORMAT_SUPPORT.md), [compatibility](COMPATIBILITY.md),
[asset model](ASSET_MODEL.md), [architecture](ARCHITECTURE.md) and
[vendor evidence](evidence/VENDORS.md) before making a compatibility claim.

Validation:

```sh
cargo test --workspace --all-targets
cargo test --workspace --all-targets --all-features
cargo clippy --workspace --all-targets --all-features -- -D warnings
python3 scripts/external_consumer.py
python3 scripts/python_consumer.py
python3 scripts/fixtures.py --fetch
cargo test -p liblivephoto --test fixtures -- --ignored
python3 scripts/independent_media.py --fixtures --output evidence/local/new-decode-run
python3 scripts/release_check.py --output evidence/local/new-release-run
bash scripts/fuzz.sh 60
```

The independent media check requires ffmpeg/ffprobe. The release check requires
Python 3.12+ and cached Cargo dependencies (`cargo fetch --locked` prepares them).
It builds unpacked crate archives, installs their CLI and tests extraction/conversion.
It does not publish packages. The last command requires nightly Rust and
`cargo-fuzz`; it uses AddressSanitizer and libFuzzer coverage.

Every CLI conversion creates a `consumer-case.json` with source/output digests and
unrun checks. See [consumer experiments](evidence/CONSUMER_CASES.md) for the two
target flows. An optional, reference-conditioned vivo dual-file experiment is
available behind `experimental-vendors`; see [vivo experiments](evidence/VIVO_EXPERIMENT.md).
All target-consumer support remains **Unverified**. External originals stay outside Git.
