# Experimental vivo Live Photo profiles

Enable `experimental-vendors` to use `experimental_vivo`. This module covers both
vivo dual-file (`JPG + MP4`) and vivo single-file (Android Motion Photo 1.0 JPEG +
`VCamera:*` XMP + embedded MP4 `uuid("vivoMediaExtInfo")` / `uuid("vivoMediaEStream")`)
profiles grounded in static analysis of `com.vivo.gallery` 3.2.10.3 (`30210003`) and
11.0.6.9 (`110006009`), a real vivo S60 single-file sample (`android-v1-sdr-02.jpg`),
and on-device verification confirming that vivo does not support HEIF Motion Photo.

The initial dual-file layout reference was VLiveConvert's [FooterUtil.kt](https://github.com/brovast/VLiveConvert/blob/main/app/src/main/java/com/vliveconvert/app/core/FooterUtil.kt)
(observed blob `10f6d9a55c02e446e69bca299fc430524f049c60`) and
[VivoDual.kt](https://github.com/brovast/VLiveConvert/blob/main/app/src/main/java/com/vliveconvert/app/core/VivoDual.kt)
(observed blob `9eda116da3206bd320c509e81327d1084b6a440d`). Static analysis of
`com.vivo.gallery` 3.2.10.3 and 11.0.6.9 refined the byte contract:

- **Footer tail (`VivoFooter`)**: accepts standard 47-byte tails, 59-byte refocus/portrait
  tails with any non-zero `refocusAlgoSource` byte in `[0, 0, 0, src, 0..0]`, legacy
  47/59-byte tail-only files (cloud-sync path), and trailing NUL-padded IDs on read;
  enforces `<= 10240` bytes on read and `< 10240` bytes on write (`DEFAULT_VERSION = 2203`).
- **`MediaExtendStream` (`VivoExtendStream`)**: bounded reverse-parsed codec for both raw
  JPEG trailers and MP4/HEIF `uuid("vivoMediaEStream")` boxes (16 MiB per-stream cap),
  with helpers for `65537` (original cover JPEG backup) and `196609` (vivo private HDR Gain Map).
- **Dual-file reader & reference-free writer**: `parse_vivo_pair` validates matching 28-byte
  IDs, extracts streams, and resolves cover timestamps following `com.vivo.gallery` 11.0.6.9
  priority (`iosVersion` -> 0 ms, `newCoverTime` ms, 30/60fps `imageTime`);
  `write_vivo_pair_minimal` emits `version: 2203` pairs without a reference profile and
  optionally embeds the original cover (`65537`).
- **Single-file writer (`write_vivo_single_file`)**: emits JPEG-only Android Motion Photo 1.0
  with `http://ns.vivo.com/photos/1.0/camera/` (`VCamera:VMotionPhotoVersion="1"`,
  `VCamera:VMotionPhotoSource="1"`, `VCamera:VMediaKitVersion="1.0.0.9"`), strips any old
  JPEG vivo trailer so the still ends cleanly at `FF D9`, mirrors `z60/n.java:c()`
  (`transferPicExtendData`) by migrating JPEG/MP4 `MediaExtendStream` and `MediaExtendInfo`
  into the embedded MP4 `uuid("vivoMediaEStream")` + `uuid("vivoMediaExtInfo")` boxes
  (stripping stale dual-file/rotation keys), and syncs/strips EXIF IFD0 Tag 700 (`0x02BC`)
  embedded XMP when present. HEIF Motion Photo is intentionally excluded because vivo
  does not support HEIF Motion Photo (`a80`/`g00` have no HEIF `mpvd` parser; confirmed on device).

```sh
# Reference-profile dual-file workflow
cargo run -p liblivephoto --example vivo_pair --features experimental-vendors -- \
  profile matching-device reference.jpg reference.mp4 new-profile
cargo run -p liblivephoto --example vivo_pair --features experimental-vendors -- \
  write new-profile/profile.json input.jpg input.mp4 new-vivo-output 1234567890123456789012345678 29

# Reference-free dual-file workflow
cargo run -p liblivephoto --example vivo_pair --features experimental-vendors -- \
  write-minimal input.jpg input.mp4 new-vivo-minimal 1234567890123456789012345678 30 30 --embed-cover
cargo run -p liblivephoto --example vivo_pair --features experimental-vendors -- \
  inspect-pair new-vivo-minimal/resource-0.jpg new-vivo-minimal/resource-1.mp4 30

# Vivo single-file Android Motion Photo 1.0 JPEG workflow
cargo run -p liblivephoto --example vivo_pair --features experimental-vendors -- \
  write-single input.jpg input.mp4 new-vivo-single 838055
```

**Observation** The tests compare encoded still and movie payloads. The
writers remove superseded vendor boxes at the end of the movie. They mark a
superseded interior box as `free` to keep the offsets of subsequent boxes.
Independent auxiliary resources require an explicit `UnmappedPolicy`.
See [Format support](../FORMAT_SUPPORT.md) for the Gallery evidence.
