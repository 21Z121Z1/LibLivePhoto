# Changes

## 0.1.0 candidate — unreleased

- Add a standalone JSON CLI for inspect, validate, extract, plan and convert.
- Add stable structured blockers, explicit bounded microsecond quantization and
  header-level Android video/AAC capability policies. Exact time remains the default.
- Add versioned resource bundles, original-source restoration and caller-associated
  auxiliary-resource import with roles and relationships.
- Add bounded range indexing/extraction and sink-based conversion output. Apple/SEF
  remux buffers remain explicit limits.
- Add non-destructive EXIF IFD0 Tag 700 (`0x02BC`) embedded XMP sync/strip in
  `liblivephoto-format` and JPEG XMP rewrites so EXIF-embedded XMP cannot drift
  behind APP1 XMP or overflow the 64 KiB APP1 limit.
- Add an installable Python subprocess adapter and independent consumer checks.
- Add digest-bound consumer-case templates and opt-in `experimental-vendors` vivo
  Live Photo support grounded in `com.vivo.gallery` 3.2.10.3 & 11.0.6.9 static
  analysis, a real vivo S60 single-file sample, and on-device confirmation that
  vivo does not support HEIF Motion Photo:
  - Dual-file reader (`parse_vivo_pair`), 47B/59B `refocusAlgoSource` footer codec
    (`version: 2203`, `< 10240`B write limit), bounded `MediaExtendStream` codec
    (`65537` original cover / `196609` HDR Gain Map), reference-free writer
    (`write_vivo_pair_minimal`), and 30/60fps cover-time resolution.
  - Single-file Android Motion Photo 1.0 JPEG profile (`write_vivo_single_file`,
    `VCamera:*` XMP preservation/writing, `uuid("vivoMediaExtInfo")` box, and
    `transferPicExtendData` stream/metadata migration).
- Record static consumer evidence for `com.miui.gallery` 5.4.3.12-1116-global
  (`5040312`) and five real `Xiaomi 18 Pro` Ultra HDR Motion Photo samples
  (verified 5/5 passing strict/standard Android 1.0 inspection with zero diagnostics).
- Add independent ffprobe/ffmpeg media checks, unpacked archive installation tests,
  RSS measurement, a JSON/range/vendor fuzz target and a Rust 1.96 CI gate.

Registry publication, default-branch integration and full device certification are
separate actions. No release or consumer certification is asserted by this entry.
