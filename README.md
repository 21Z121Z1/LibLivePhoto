# LibLivePhoto

[简体中文](README.zh-CN.md)

**LibLivePhoto** is a Rust library and `llp` CLI for working with Apple Live Photos, Android Motion Photos, and Samsung SEF files.

These formats all combine a still image with a short video, but store them differently. LibLivePhoto can inspect their contents, extract the original media, and build supported output formats. The C/JNI, Android AAR, Swift, and WASM bindings are experimental.

Rust 1.88+. Rust core and `llp` are the supported 0.1 release surface; the
`xdremux-compat` feature and platform bindings remain experimental.

## Quick start

Clone the repository and build the CLI:

```sh
git clone https://github.com/21Z121Z1/LibLivePhoto.git
cd LibLivePhoto
cargo build --locked -p liblivephoto-cli
./target/debug/llp version
```

To use the library in a Rust project next to the `LibLivePhoto` directory, add this to your project's `Cargo.toml`:

```toml
[dependencies]
liblivephoto = { path = "../LibLivePhoto/crates/liblivephoto" }
```

```rust,no_run
use liblivephoto::{Input, MotionPhoto, ParseOptions};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bytes = std::fs::read("input.jpg")?;
    let photo = MotionPhoto::parse(Input::SingleFile(&bytes), ParseOptions::compatible())?;
    photo.validate()?;
    let mut video = std::fs::File::create_new("video.mp4")?;
    photo.extract(photo.motion_video(), &mut video)?;
    Ok(())
}
```

Versioned source and SDK downloads are available from [GitHub Releases](https://github.com/21Z121Z1/LibLivePhoto/releases). Registry installation commands and actual registry availability are separate; see [Releasing](RELEASING.md). The source build above works without a LibLivePhoto registry upload.

## Examples

Run these commands from the repository root. The [demo files](web/public/demo/provenance.json) contain generated media released under CC0.

### Inspect a file

```sh
./target/debug/llp parse web/public/demo/motion-photo.jpg
```

The report shows the format, resources, photo time, `layoutInvariants`
(video EOF alignment, GainMap/MPF ordering, generation mixing) and
`videoSummary` (duration, dimensions, rotation, codecs, brands and `moov` box
order) read from the containers. Host apps keep their own thresholds.

### Extract the video

```sh
./target/debug/llp extract web/public/demo/motion-photo.jpg --video --out llp-demo-extracted
```

This creates `llp-demo-extracted/resource-1.mp4`. The output directory must not already exist.

### Probe without reading the whole file

```sh
./target/debug/llp probe web/public/demo/motion-photo.jpg
```

`probe` opens a local file, reads only bounded header and trailer regions, and
reports the format, dialect, still/movie ranges, file size and exact bytes read.
Use it for large files or for a gallery's live-photo badge pass. For local files above 32 MiB, `parse`, `check`,
`extract`, `demux` and `strip` also use the bounded streaming path and report
`"streamed": true`.

### Demux a clean still and movie

```sh
./target/debug/llp demux web/public/demo/motion-photo.jpg --out llp-demo-demuxed
./target/debug/llp strip web/public/demo/motion-photo.jpg --out llp-demo-still
```

`demux` writes a clean still and the embedded movie. `strip` writes only the
clean still. The still keeps its encoded pixels, EXIF, ICC profile and GainMap
data. The writers remove Motion Photo XMP, the movie and vendor trailers without
re-encoding pixels. A stripped still is not recognized as a Motion Photo.

### Read XMP

```sh
./target/debug/llp xmp web/public/demo/motion-photo.jpg
```

`xmp` accepts a raw XMP document or extracts the XMP packet from a supported
container before parsing.

### Build and check a Motion Photo

```sh
./target/debug/llp build web/public/demo/cover.jpg --movie web/public/demo/motion.mp4 --time 13/16 --target google-jpeg --out llp-demo-built
./target/debug/llp build web/public/demo/cover.jpg --movie web/public/demo/motion.mp4 --time 13/16 --target oplus-jpeg --out llp-demo-oplus
./target/debug/llp build web/public/demo/cover.jpg --movie web/public/demo/motion.mp4 --time 13/16 --target vivo-jpeg --out llp-demo-vivo
./target/debug/llp build web/public/demo/cover.jpg --movie web/public/demo/motion.mp4 --time 13/16 --target xiaomi-jpeg --out llp-demo-xiaomi
./target/debug/llp build web/public/demo/cover.jpg --movie web/public/demo/motion.mp4 --time 13/16 --target vivo-pair --pair-id motionphoto00010001000000000 --out llp-demo-vivo-pair
./target/debug/llp check llp-demo-built/assetMP.jpg
```

`13/16` is the photo time in the demo. The check reads the generated `assetMP.jpg`. Google JPEG, HEIC, and AVIF builds use that `MP` suffix. It does not prove Google Photos playback.

## Format support

The table covers implemented operations and tested file layouts. See [Format support](FORMAT_SUPPORT.md) for the details.

| Format | Read | Extract | Build / convert |
| --- | --- | --- | --- |
| Android Motion Photo JPEG | Yes | Yes | `google-jpeg` |
| Android HEIF (`mpvd`) | Yes | Yes | `google-heif` |
| Android AVIF (`mpvd`) | Limited samples | Limited samples | `google-avif` |
| Apple Live Photo (JPEG/HEIF + MOV) | Yes | Yes | `apple` pair or `apple-pvt` directory |
| Samsung SEF JPEG (106/107) | Yes | Yes¹ | `samsung-jpeg-sef`² |
| Legacy Google MicroVideo | Synthetic samples | Synthetic samples | Android format or source copy |
| OPPO / OnePlus / realme OLive JPEG | Yes | Yes | `oplus-jpeg` |
| vivo single-file JPEG (VCamera + embedded MP4 boxes) | Yes | Yes | `vivo-jpeg` |
| vivo dual-file JPEG + MP4 pair | Partial | Yes¹ | `vivo-pair` |
| Xiaomi Gallery JPEG | Yes | Yes | `xiaomi-jpeg` |
| Selected Honor, Huawei, Meizu and ZTE extensions | Partial | Partial | Standard format or sidecars; no native writer |

¹ Ambiguous Samsung records need explicit selection. ² Samsung writing requires an unknown photo time.

The maintainer has completed device verification. This table describes implemented
layouts and automated coverage; the device/OS/operation combinations have not yet
been itemized in the public [compatibility record](COMPATIBILITY.md#device-verification).

## Limitations

Extraction can preserve the original media bytes. `llp check` verifies supported file structures. Neither result proves that a device will accept the file.

The CLI and shared interface accept up to **128 MiB** of combined input; Android services accept up to **32 MiB**. Parsing is not streaming. Remuxing does not support fragmented movies or top-level boxes such as `sidx`.

Writers support source preservation, Android JPEG/HEIF/AVIF, Apple still+MOV
pairs, Samsung JPEG SEF, and the promoted OPlus, vivo single-file/pair and Xiaomi
JPEG targets. Their `target_consumer` state remains `Unverified` until the device
sample pack has been accepted. `TargetProfile::recommended_for_manufacturer`
maps a device manufacturer string to the least surprising target without binding
a host to a device. Honor, Huawei, Meizu and ZTE writers are not implemented.
Writers do not transcode media. ¹ The vivo pair target requires a caller-owned
pairing identifier.

More details: [CLI](CLI.md) · [Compatibility](COMPATIBILITY.md) · [Native SDK](NATIVE_SDK.md) · [Java/JNI](java/README.md) · [Android](android/README.md) · [Swift](apple/README.md) · [WASM](web/README.md).

Build and test records are in [Verification](docs/VERIFICATION.md).
See [Changes](CHANGELOG.md) and [Releasing](RELEASING.md) for the 0.1.x compatibility
policy and release checks. License: [Apache-2.0](LICENSE).
