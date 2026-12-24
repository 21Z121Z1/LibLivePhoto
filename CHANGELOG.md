# Changelog

[简体中文](CHANGELOG.zh-CN.md)

## 0.2.0 — 2026-12-24

Release convergence and correctness hardening over the unreleased work below:

- Fix silent color-field and metadata handling during build and conversion (conformance failures now block conversion; Edit List removal preserves sample timing; gained/rounded photo-time checks and orientation/dialect policies are enforced explicitly).
- Make metadata edits preserve JPEG MPF and Gain Map payloads, and keep repeated Android saves byte-identical.
- Improve parser and stream-reader robustness against malformed or truncated JPEG/SEF/box structures, harden JNI/native/Android descriptor lifecycle and bounds, and fix Swift bridge `photoTime` decoding.
- Honor `CARGO_TARGET_DIR` (including relative paths) across packaging, verification and differential scripts.
- Require exact-`main` SHA verification and unfiltered `push` CI on `main` for all four release-gate workflows; remove the one-time `v0.1.0` push-publish workflow and add loopback sparse-registry publication idempotency/recovery tests.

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

- Default Android write-side XMP to `GCamera:`; readers accept other prefixes bound to the same URI.
- Extract XMP from JPEG, HEIF, AVIF and SEF with `llp xmp`.
- Add `LayoutInvariantReport`, `layoutInvariants` in `llp check`, and container-only `EmbeddedVideoSummary`.
- Add `MotionPhoto::demux`, `MotionPhoto::strip_to_still`, `llp demux` and `llp strip` without re-encoding the still.

- Add bounded `probe_reader` / `probe_path` and `llp probe`, reporting file ranges and bytes read; add `MotionPhotoStream` exports and `parse_movie_info_reader`.
- Support single-file streaming CLI operations above 32 MiB and Android descriptor streaming (2 GiB input budget), retaining legacy snapshot interfaces and independent metadata budgets.

- Promote `OplusJpeg`, `VivoJpeg`, `VivoPair` and `XiaomiJpeg` to default build targets, with manufacturer routing, CLI exposure and compatibility aliases for the experimental modules.
- Enforce the 65502-byte OPlus APP1 XMP limit and clear only the EXIF UserComment OLive bit during still stripping.

- Xiaomi JPEG requires a known time to be exactly representable as nonnegative i32 microseconds; unknown time becomes zero and is reported as generated, not exact preservation. OPlus and vivo single-file targets use their XMP time contracts without Xiaomi's i32 cap. The vivo pair uses the default frame-index mapping and reports quantization or synthesized cover time. Independent auxiliary resources follow `Reject`, `PreserveSidecars` or `DropExplicitly`.

- Add first-class read-only HDR / Gain Map metadata inspection (`HdrGainMapSummary`, `MotionPhoto::hdr_summary`, `inspect_still_hdr_summary`, `parse_jpeg_mpf`) and expose `hdrSummary` in `llp parse`, `llp check`, `llp probe`, `llp demux`, and `llp strip`.
- Validate JPEG MPF (`0xB000`/`0xB001`/`0xB002`) secondary image bounds, SOI markers, and `Container:Directory` `GainMap` length consistency; preserve `hdrgm:*`, `OpCamera:hdrVersion`, ISO 21496-1 APP2 payloads, and HEIF `tmap` / GainMap `auxC` items byte-for-byte across JPEG/HEIF build, demux, and strip paths.

## 0.1.0 — 2026-11-06

First ordinary release of the Rust core and `llp` CLI.
GitHub Releases provides source and SDK archives and records the crates.io publication status.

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

The 0.1.0 record summarizes completed device testing. [Compatibility](docs/COMPATIBILITY.md#device-verification).

## Compatibility policy

For the supported Rust core and `llp`, patch releases in 0.2.x preserve public
source compatibility and existing CLI option/JSON field meanings. Breaking
changes require a new minor version. JSON consumers must accept additional
fields and diagnostics; human-readable messages are not stable identifiers.
The minimum Rust version remains 1.88 throughout 0.2.x. Experimental bindings,
`experimental-vendors` and `xdremux-compat` are outside this guarantee and will document incompatible changes.
