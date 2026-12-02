# Fixture policy

[简体中文](README.zh-CN.md)

The copyright holder authorized LibLivePhoto to publish the device originals
listed in the [real sample manifest](real-samples/manifest.json) for format
research and testing. The versioned set contains one sample per vendor.
The manifest records the XDRemux source revision and SHA-256 for each file.
Third-party use is governed by the
[XDRemux Research Fixture Permission](https://github.com/21Z121Z1/XDRemux/blob/ca2703d56c8224f4cc95ccbaefa2f49640b5caec/fixtures/LICENSE.md).
Keep these originals out of published library packages.

Tests for the [external fixture manifest](manifest.json) use exact bytes from
a supplied directory or local cache. Keep downloads for that manifest and the
cache out of Git and CI artifact uploads.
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
independent vivo files and all 31 stream payloads in each.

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
