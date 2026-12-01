# Changelog

[简体中文](CHANGELOG.zh-CN.md)

## Unreleased

- `llp build --target apple-pvt` writes an Apple `.pvt` directory from a Live Photo
  pair or another supported input. `llp parse` and `llp check` read that directory.
  An existing pair keeps its bytes. A new pair uses `--pair-id` and the existing
  Apple still/movie writers. Photos import is not claimed.

- Add executable contracts for OPlus, vivo, Xiaomi, Honor, Huawei, Meizu,
  ZTE and Apple. The fixture job checks the SHA-256 of each public sample.
- Read bounded Honor, Huawei and Meizu JPEG trailer or XMP forms in Compatible
  mode. Expose the ColorOS and older Xiaomi Gallery JPEG probes.
- Preserve JPEG GainMap directories and MPF references during metadata edits.
  Replace a bounded old motion payload and keep repeated Android saves identical.
- Validate the Apple still-image-time sample and compute its exact edited time.
  Keep an identical remux byte for byte. Preserve HEIF XMP that describes
  auxiliary items.
- Enable the experimental OPlus JPEG and vivo single-file and minimal
  dual-file writers with `experimental-vendors`.

- Write Android Motion Photo and still-only XMP with the `GCamera:` prefix.
  Readers resolve the camera namespace by URI, so `Camera:`, `GCamera:` and
  custom document prefixes still parse; tests cover each form.
- `llp xmp` extracts and parses the XMP packet from JPEG, HEIF, AVIF and SEF
  containers and keeps accepting a raw XMP document.
- Add `LayoutInvariantReport` and the `llp check` `layoutInvariants` object:
  video EOF alignment, trailing undeclared bytes, GainMap and MPF ordering, and
  Motion Photo / legacy MicroVideo mixing.
- Add `MotionPhoto::demux` and `MotionPhoto::strip_to_still`, plus `llp demux`
  and `llp strip`, to produce a clean still and the embedded movie without
  re-encoding the still.
- Add a pure-container `EmbeddedVideoSummary` (duration, coded and display
  dimensions, rotation, video/audio codec, brands, `moov` order, size) to
  `llp parse` and `llp check`. Host apps keep the threshold policy.

- Add a bounded `Read + Seek` probe (`llp probe`, protocol
  `{"action":"probe"}`) that reports the format, dialect, ranges and exact bytes
  read without snapshotting the whole file. Add streaming `extract_video_to`,
  `demux_to` and `strip_to_still_to` exports and `parse_movie_info_reader`.
- Decouple Android file size from metadata memory budgets: a 2 GiB streaming
  descriptor path serves `probe`, `extract`, `demux` and `strip`, while the
  legacy byte-snapshot path keeps its 32 MiB service and 128 MiB JNI limits and
  XMP/moov/box/XML budgets stay independent.
- Promote OPlus JPEG, vivo single-file JPEG, vivo minimal dual-file pair, and
  Xiaomi JPEG writers into `TargetProfile` (`OplusJpeg`, `VivoJpeg`, `VivoPair`,
  `XiaomiJpeg`) in the default build, exposed via `llp build --target
  oplus-jpeg|vivo-jpeg|vivo-pair|xiaomi-jpeg` and `TargetProfile::recommended_for_manufacturer`.
  Enforce the 65502-byte APP1 XMP limit on OPlus JPEG output, clear the OPlus
  `EXIF UserComment` olive bit (`0x800000`) during `strip_to_still`, and keep
  `experimental-vendors` as a compatibility feature alias.

## 0.1.0 — 2026-11-06

First ordinary release of the Rust core and `llp` CLI.
GitHub SDK/source releases and crates.io uploads have separate availability.

- Inspect, extract, structurally check and convert supported Apple Live Photo,
  Android Motion Photo and Samsung SEF layouts without transcoding media.
- Preserve exact resource bytes and rational photo time under explicit conversion
  and unmapped-resource policies; expose bounded vendor metadata inspection.
- Declare Rust 1.88 as the minimum supported toolchain.
- Provide English and Simplified Chinese documentation and release notes.
- Include the synthetic data required by the crate tests and examples, package
  READMEs and license texts, and verify consumers outside the source repository.
- Provide host SDK archives with dependency notices, source identity and hashes.
- Keep C/JNI, Android AAR, Swift, WASM and `xdremux-compat` experimental.

The maintainer reports device verification complete. The public record does not
yet itemize device/OS/operation combinations; see [Compatibility](COMPATIBILITY.md#device-verification).
Automated build receipts describe their own scope.

## Compatibility policy

For the supported Rust core and `llp`, patch releases in 0.1.x preserve public
source compatibility and existing CLI option/JSON field meanings. Breaking
changes require a new minor version. JSON consumers must accept additional
fields and diagnostics; human-readable messages are not stable identifiers.
The minimum Rust version remains 1.88 throughout 0.1.x. Experimental bindings,
`experimental-vendors` and `xdremux-compat` are outside this guarantee and will document incompatible changes.
