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

Reports are JSON on stdout, including resources, photo time, and container-level `layoutInvariants` and `videoSummary`.

### Extract the video

```sh
./target/debug/llp extract web/public/demo/motion-photo.jpg \
    --video --out llp-demo-extracted
```

`--out` creates a new directory.

### Bounded streaming probe

```sh
./target/debug/llp probe web/public/demo/motion-photo.jpg
```

`probe` reads bounded container structures from a seekable file and reports format, dialect, still/movie ranges, file size and bytes read. Supported single-file operations can stream local files above 32 MiB.

### Demux and read XMP

```sh
./target/debug/llp demux web/public/demo/motion-photo.jpg --out llp-demo-demuxed
./target/debug/llp strip web/public/demo/motion-photo.jpg --out llp-demo-still
./target/debug/llp xmp web/public/demo/motion-photo.jpg
```

`demux` writes a clean still and movie; `strip` writes only the still without re-encoding it. `xmp` accepts a container or raw XMP.

### Build and check a Motion Photo

```sh
./target/debug/llp build web/public/demo/cover.jpg \
    --movie web/public/demo/motion.mp4 --time 13/16 \
    --target google-jpeg --out llp-demo-built
./target/debug/llp check llp-demo-built/assetMP.jpg
```

## Format support

| Format | Read | Extract | Build |
| --- | --- | --- | --- |
| Android Motion Photo (JPEG, HEIF `mpvd`, AVIF `mpvd`) | Yes | Yes | `google-jpeg`, `google-heif`, `google-avif` |
| Apple Live Photo (JPEG/HEIF + MOV, `.pvt`) | Yes | Yes | `apple`, `apple-pvt` |
| Samsung SEF JPEG (106/107) | Yes | Yes | `samsung-jpeg-sef` |
| Legacy Google MicroVideo | Yes | Yes | Convert to Android Motion Photo |
| OPlus / vivo / Xiaomi JPEG | Supported layouts | Yes | `oplus-jpeg`, `vivo-jpeg`, `vivo-pair`, `xiaomi-jpeg` |
| Honor, Huawei, Meizu and ZTE extensions | Partial | Partial | Standard targets |

For input layouts and target requirements, see [Format support](docs/FORMAT_SUPPORT.md).

Vendor JPEG targets are available in the default build; `vivo-pair` requires a caller-supplied pairing identifier. `TargetProfile::recommended_for_manufacturer` recommends a target by manufacturer and still MIME, not verified device Gallery acceptance.

## Notes and boundaries

- Track remuxing requires a nonfragmented MP4 or MOV without a top-level
  `sidx` box.
- Legacy snapshot input is capped at 128 MiB, or 32 MiB for Android services. Supported single-file streaming paths allow up to 2 GiB; metadata and client response budgets remain separate.
- The Rust core and `llp` are the supported interfaces in the 0.1 series.
  C/JNI, Android AAR, Swift, WASM, and `xdremux-compat` are experimental.

## Documentation and license

- [CLI](docs/CLI.md) · [Format support](docs/FORMAT_SUPPORT.md) · [Compatibility](docs/COMPATIBILITY.md)
- [Native SDK](docs/NATIVE_SDK.md) · [Java/JNI](java/README.md) · [Android](android/README.md) · [Swift](apple/README.md) · [WASM](web/README.md)
- [Verification](docs/VERIFICATION.md) · [Changelog](CHANGELOG.md) · [Releasing](docs/RELEASING.md) · [License](LICENSE)
