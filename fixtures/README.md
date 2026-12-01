# Fixture policy

[简体中文](README.zh-CN.md)

The manifest references immutable fixtures in the user's public XDRemux repository.
That repository publishes the source bytes under its fixture acceptance contract.
This repository does not redistribute those photographs or their personal metadata.
Tests use exact bytes from a supplied directory or from a local cache.
Downloaded camera files and the cache are excluded from Git and CI uploads.
The source publication does not establish a general third-party media license.
Do not redistribute these files as library package contents.
Synthetic vectors in Rust tests are original test data under this repository's license.

`bindings/` contains only original synthetic integration inputs. The new
`camera-album.jpg` is the existing owned test cover plus an independently
constructed footer, with a neutral ID and opaque scientific-notation JSON.
SHA256:`78c67e88f5cc0fbe35ca8ffa0892a41467951aa6ec4cd5f5e663638c3b8367d3`.
It tests C/JNI transport and preservation; it is not original-device or Gallery
interoperability evidence. `cargo run -p liblivephoto --example binding_fixtures
-- NEW_DIRECTORY` reproduces the binding vectors using CREATE_NEW.

`vivo-stream-motion.jpg` combines the same owned JPEG/H.264 demo with separately
authored UUID framing, duplicate opaque keys and a neutral CameraAlbum footer.
SHA256:`78c40253278409fa8818c3f6f56a81a356aa52d3c711101cca2f08d9cb8cce36`.
It exercises actual C/JNI metadata transport and byte identity, not a native vivo
writer or Gallery. The generator reproduces all six inputs; the previous five
remain byte-for-byte unchanged. Public-original tests separately verify both
independent vivo files and all31 stream payloads in each; those originals are
not committed or packaged.

Fetch and verify the public corpus:

```sh
cargo run --locked --manifest-path tools/xtask/Cargo.toml -- fixtures --fetch
LIBLIVEPHOTO_FIXTURE_ROOT="$PWD/fixtures/cache" cargo test -p liblivephoto --test fixtures -- --ignored
```

The public contract test requires every public fixture and checks its SHA-256.

```sh
LIBLIVEPHOTO_FIXTURE_STRICT=1 cargo test -p liblivephoto --features experimental-vendors --test vendor_conformance
```

The `local_only_fixtures` manifest lists hashes for private originals.
For a full run, set `LIBLIVEPHOTO_FIXTURE_ROOT` to a directory with the
public fixture paths and each private original at `extra/<sha256>.jpg`.
The full run fails if a listed file is absent or its digest differs.
