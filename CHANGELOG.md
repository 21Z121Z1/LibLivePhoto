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
- Add opt-in `experimental-vendors` OPlus / ColorOS single-file JPEG writer
  (`experimental_oplus::write_oplus_jpeg`) and non-destructive EXIF `UserComment`
  rewriting (`liblivephoto_format::replace_exif_user_comment`):
  - Writes standard Motion Photo 1.0 XMP alongside `OpCamera:*` attributes
    (`OLivePhotoVersion`, `VideoLength`, `MotionPhotoPrimaryPresentationTimestampUs`,
    `MotionPhotoOwner`, and optional trim/control fields) while preserving `hdrgm:*`
    and still-owned `GainMap` items.
  - Parses and bitwise-ORs bit 23 (`0x0080_0000` / `8388608`) into OPlus EXIF
    `UserComment` decimal tagflags (`oplus_`, `Oplus_`, `oppo_`, `ASCIIOplus_`,
    `ASCIIoppo_`) without clobbering existing HDR/ProXDR bits.
  - Normalizes `APP1(Exif)` -> `APP1(XMP)` -> `APP2(MPF)` ordering with exact MPF
    offset remapping, and synthesizes a 1-entry Big-Endian MPF v0100 (excluding the
    appended video) when the source JPEG has no MPF segment.
- **Observation** The standard JPEG and experimental OPlus and vivo writers
  pass repeat-write tests. JPEG replacement removes old motion fields and
  payload at a verified boundary. Tests compare the GainMap directory entry,
  MPF ranges, encoded bytes and presentation time. OPlus keeps edit controls
  with the same movie. vivo replaces old end-of-file extension boxes.
- Add seven vendor contracts and tests tied to their clause IDs.
  **Gallery observation (L2-Gallery)** The vivo pairing footer can end with
  an additional 31-byte suffix. **Library observation** The pair reader
  accepts the suffix. The single-file writer removes a replaced embedded
  movie before it collects still extension data. The minimal pair writer
  compares the still media before the old footer.
- **Observation** Compatible mode reads the bounded Honor and Huawei
  `LIVE_` layouts and the legacy Meizu XMP length and cover time. The tests
  check exact extraction, invalid lengths and source or trailer preservation.
  Gallery acceptance is UNKNOWN for Honor, Huawei, Meizu and ZTE.
- **Gallery observation (L2-Gallery)** Compare Xiaomi Gallery 4.3.1.15-global
  and 5.4.3.12-1116-global with the standard Android JPEG directory.
  **Fixture observation (L3-Fixture)** The manifest includes one Ultra HDR
  Xiaomi original. Five more Xiaomi 18 Pro samples pass strict inspection.
  **Inference** Xiaomi and the examined ZTE directory path use the standard
  writer. See [Format support](FORMAT_SUPPORT.md) for the evidence and limits.
- Add independent ffprobe/ffmpeg media checks, unpacked archive installation tests,
  RSS measurement, a JSON/range/vendor fuzz target and a Rust 1.96 CI gate.

Registry publication, default-branch integration and full device certification are
separate actions. No release or consumer certification is asserted by this entry.
