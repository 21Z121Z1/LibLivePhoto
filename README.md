# LibLivePhoto

[简体中文](README.zh-CN.md)

LibLivePhoto provides a safe Rust library (`unsafe_code = "forbid"`) and the
`llp` CLI for inspecting Apple Live Photos, Android Motion Photos, and Samsung
SEF files, extracting their original media, and building new files without
transcoding. It requires Rust 1.88+ and is licensed under Apache-2.0.

## Quick start

### Command line

```sh
git clone https://github.com/21Z121Z1/LibLivePhoto.git
cd LibLivePhoto
cargo build --locked -p liblivephoto-cli
./target/debug/llp version
```

Prebuilt SDK archives with `llp` are on [GitHub Releases](https://github.com/21Z121Z1/LibLivePhoto/releases).

### Rust library

The path dependency below assumes your Cargo project is next to the
`LibLivePhoto` checkout.

```toml
[dependencies]
liblivephoto = { path = "../LibLivePhoto/crates/liblivephoto" }
```

```rust,no_run
use liblivephoto::{Input, MotionPhoto, ParseOptions};
use std::fs::{self, File};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let input = fs::read("../LibLivePhoto/web/public/demo/motion-photo.jpg")?;
    let photo = MotionPhoto::parse(Input::SingleFile(&input), ParseOptions::compatible())?;
    let output = File::create_new("video.mp4")?;
    photo.extract(photo.motion_video(), output)?;
    Ok(())
}
```

## CLI examples

Run these examples from the `LibLivePhoto` checkout.

### Inspect a file

```sh
./target/debug/llp parse web/public/demo/motion-photo.jpg
```

Reports are JSON on stdout.

### Extract the video

```sh
./target/debug/llp extract web/public/demo/motion-photo.jpg \
    --video --out llp-demo-extracted
```

`--out` creates a new directory.

### Build and check a Motion Photo

```sh
./target/debug/llp build web/public/demo/cover.jpg \
    --movie web/public/demo/motion.mp4 --time 13/16 \
    --target google-jpeg --out llp-demo-built
./target/debug/llp check llp-demo-built/assetMP.jpg
```

`llp check` validates the container structure.

## Format support

| Format | Read | Extract | Build |
| --- | --- | --- | --- |
| Android Motion Photo (JPEG) | Yes | Yes | `google-jpeg` |
| Android Motion Photo (HEIF `mpvd`) | Yes | Yes | `google-heif` |
| Android Motion Photo (AVIF `mpvd`) | Yes | Yes | `google-avif` |
| Apple Live Photo (JPEG/HEIF + MOV) | Yes | Yes | `apple` |
| Apple Live Photo (`.pvt` directory) | Yes | Yes | `apple-pvt` |
| Samsung SEF JPEG (106/107) | Yes | Yes | `samsung-jpeg-sef` with unknown photo time |
| Legacy Google MicroVideo | Yes | Yes | Convert to Android Motion Photo |
| OPlus ColorOS JPEG | Yes | Yes | `google-jpeg` or OPlus JPEG (Rust) |
| Xiaomi Android-style JPEG | Yes | Yes | `google-jpeg` |
| vivo single-file JPEG | Yes | Yes | `google-jpeg` or vivo JPEG (Rust) |
| vivo still + MP4 pair | Rust | Embedded streams (Rust) | vivo JPEG + MP4 (Rust) |
| Honor JPEG with a `LIVE_` footer | Yes | Yes | `google-jpeg` |

For per-format requirements and the `experimental-vendors` Cargo feature, see [Format support](FORMAT_SUPPORT.md).

## Notes and boundaries

- Track remuxing requires a nonfragmented MP4 or MOV without a top-level
  `sidx` box.
- `llp` and the shared interface accept up to 128 MiB of combined input in memory.
  Android services cap combined input at 32 MiB.
- The Rust core and `llp` are the supported interfaces in the 0.1 series.
  C/JNI, Android AAR, Swift, WASM, and `xdremux-compat` are experimental.

## Documentation and license

- [CLI](CLI.md) · [Format support](FORMAT_SUPPORT.md) · [Compatibility](COMPATIBILITY.md)
- [Native SDK](NATIVE_SDK.md) · [Java/JNI](java/README.md) · [Android](android/README.md) · [Swift](apple/README.md) · [WASM](web/README.md)
- [Verification](docs/VERIFICATION.md) · [Changelog](CHANGELOG.md) · [Releasing](RELEASING.md) · [License](LICENSE)
