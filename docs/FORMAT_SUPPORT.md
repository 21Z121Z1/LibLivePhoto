# Format support

[简体中文](FORMAT_SUPPORT.zh-CN.md)

The tables list supported file layouts, write targets, and automated checks. Device results are recorded in [Compatibility](COMPATIBILITY.md#device-verification).

## Motion photo layouts

| Layout | Read and extract | Write | Automated checks |
| --- | --- | --- | --- |
| Android Motion Photo 1.0 JPEG | XMP directory and appended movie | `google-jpeg` | Original fixtures, round trips, exact time and media bytes, malformed directories |
| Android HEIF `mpvd` | XMP directory and movie box | `google-heif` | Original fixtures, coded items and time, malformed extents |
| Android AVIF `mpvd` | Same directory and movie box with an AVIF still | `google-avif` | Synthetic cases, generated AVIF compared with a reference parser and decoded by FFmpeg |
| Apple JPEG/HEIF + MOV | Match the still and movie identifiers and read still-image-time | `apple` | Original iPhone 15 pair and generated fixtures, pairing, encoded media and timed metadata |
| Apple `.pvt` directory | One JPEG/HEIC still, one MOV, and a version-1 XML plist | `apple-pvt` keeps bytes of an existing pair | Package members, plist and pairing |
| Legacy Google MicroVideo | XMP `MicroVideoOffset` locates the appended video | Android Motion Photo or source copy | Synthetic directory, offset and range cases |
| Samsung SEF 106/107 | Direct and pointer records, including versionless HEIF samples | `samsung-jpeg-sef` writes a direct JPEG record | Original records, directory bounds, malformed pointers and explicit video selection |

Android JPEG writes `GCamera:MotionPhoto=1`, `GCamera:MotionPhotoVersion=1`, and `Container:Directory` in XMP. HEIF and AVIF append replacement metadata and the top-level `mpvd` movie box while keeping coded image items in place. The previous `meta` box becomes an equal-size `free` box. `Primary` padding equals the `mpvd` header size, 8 or 16 bytes. See [Google Motion Photo tests](../crates/liblivephoto/tests/google_motion_photo.rs).

Apple reads the `mebx` still-image-time marker in the media timeline and maps it through the supported unit-rate media edit and empty edit. It returns the media time when the movie has no edit list. A `.pvt` packages a validated pair with `PFVideoComplementMetadataVersionKey` set to the string `"1"`.

Samsung `SEFH` directories end with an `SEFT` footer in the file tail or a HEIF `sefd` box. `MotionPhoto_Data` records may contain video directly or locate it through `mpv2`/`mpv3` or `mpvd`. Default parsing requires a unique primary declaration. Use explicit SEF record selection for other validated movies. The JPEG writer requires unknown time and an explicit policy for unmapped resources. For a known time, use an Android target or source copy. See [CLI selection](CLI.md#extract-media-and-metadata).

## Vendor extensions

Standard writers use `TargetProfile`. The default build includes the OPlus JPEG writer and the vivo pair and writer APIs below. The linked contracts identify the observed fields and the tests for each layout. [Vendor contracts](../evidence/contracts/vendors/)

| Layout | Read and extract | Write | Automated checks |
| --- | --- | --- | --- |
| OPlus ColorOS 15/16 JPEG | JPEG probe and original single- and dual-stream files | Source copy, Android conversion, or OPlus JPEG | LPEX, APP order, MPF references, GainMap, and XMP. Stream 2 is kept as opaque data. |
| OPlus OpCamera XMP and JXRS | Plain, short, checksum, and JSON-directory layouts. HEIC declarations are distinct from video extents. | Source copy or standard targets with explicit unmapped-resource policy | Synthetic/reference tests separate from the LPEX fixtures. Retains checksum bytes with opaque semantics. |
| Xiaomi Android-style JPEG | Android directory, legacy cover time, and GainMap | Standard Android JPEG | Gallery probe and original JPEG fixtures |
| vivo Android JPEG and JPEG/HEIF + MP4 pair | JPEG XMP, paired identifiers and footer/UUID extents. Paired-file parsing uses the Rust API. | Android target or vivo single-file JPEG, minimal JPEG/MP4 pair, or reference JPEG/MP4 pair | JPEG fixtures, metadata transfer, XMP, and EXIF Tag 700 |
| `CameraAlbum55` footer | Framing, raw JSON, declarations, and limits | Read-only metadata | Synthetic inputs and malformed declarations |
| vivo `vivoMediaEStream` / `vivoMediaExtInfo` UUIDs | Contiguous snapshots starting with `ftyp`. Two originals contain 31 opaque streams each. | Source movie bytes or vivo UUID writer | Ordered payloads, directory and framing extents, duplicate keys, malformed sizes and budgets |
| Xiaomi and vivo portrait/depth data | Preserve opaque bytes while stream roles and associations are unknown | Source copy or explicit sidecars | Byte comparisons |
| Honor JPEG `LIVE_` and backward TLV | JPEG trailer, length and video ranges | Source copy or Android JPEG with optional sidecars | 20-, 40-, and 60-byte trailers and trim metadata cleanup |
| Huawei JPEG `LIVE_` | Shared 40-byte fallback trailer. CameraKit's private layout is unknown. | Source copy or Android JPEG with optional sidecars | Fallback lengths and video bounds |
| Meizu legacy JPEG and Android directory | SDK fields, cover selection, and video ranges | Standard Android JPEG | Synthetic inputs and legacy XMP cleanup |
| ZTE Android directory | SDK container fields | Standard Android JPEG | Synthetic video MIME, exact time, and repeated-save byte comparisons |
| HarmonyOS MovingPhoto | Platform API integration in the caller | Caller uses the platform API | Public API research |

## Parser and remux limits

- Strict parsing requires the standard layout or explicit Apple pairing. Compatible parsing can use a valid SEF directory when the Android directory is unusable. Forensic parsing reports recovery provenance and leaves missing time unknown.
- The Rust parser reads supplied snapshots in memory. Increase `ParseOptions::max_input_bytes` for larger inputs. Track remuxing accepts supported self-contained, nonfragmented movie layouts. See [CLI track operations](CLI.md#track-operations).
- The syntax suite covers ICC 4.4 envelope checks, AAC-LC PCE channel declarations, entry-version 0/1 `wave`/`esds`, and nonfragmented `stz2` index widths 4/8/16. It checks byte preservation, exact time, and malformed inputs. [Syntax fixtures](../fixtures/syntax/README.md)

The repository ships synthetic test vectors and hashes for external originals. For the pinned Google Photos scanner, see [Compatibility](COMPATIBILITY.md#android-output-and-google-photos-scanner).

Standard Android writers use `GCamera:`; still-only XMP uses `GCamera:MotionPhoto="0"`. Readers resolve the namespace by URI and accept other prefixes.

Bounded streaming probes and exports support the corresponding JPEG, HEIF/AVIF and vendor layouts. `parse_movie_info_reader` reads movie container structure without loading `mdat`. File-size budgets are independent of XMP, `moov`, `meta` and other metadata budgets; still rewriting may require bounded buffering.

`TargetProfile` adds `OplusJpeg`, `VivoJpeg`, `VivoPair` and `XiaomiJpeg` in the default build. `experimental-vendors` and the previous experimental module paths remain for compatibility. OPlus output rejects APP1 XMP packets exceeding 65502 bytes; JPEG still stripping clears the OLive bit (`0x800000`) while retaining other tagflag bits.

Xiaomi JPEG requires a known time to be exactly representable as nonnegative i32 microseconds; unknown time becomes zero and is reported as generated, not exact preservation. OPlus and vivo single-file targets use their XMP time contracts without Xiaomi's i32 cap. The vivo pair uses the default frame-index mapping and reports quantization or synthesized cover time. Independent auxiliary resources follow `Reject`, `PreserveSidecars` or `DropExplicitly`.

Read-only HDR and Gain Map inspection (`HdrGainMapSummary`, exposed as `hdrSummary` in `llp parse`, `llp check`, `llp probe`, `llp demux`, and `llp strip`) parses JPEG APP2 `MPF\0` multi-picture entries and integrity checks, XMP `hdrgm:*` / `HDRGainMap:*` / `OpCamera:hdrVersion` fields, JPEG APP2 ISO 21496-1 (`urn:iso:std:iso:ts:21496:-1` / `urn:iso:std:iso:21496:-1`) payloads, and HEIF `tmap` derived items and GainMap `auxC` items (`urn:com:apple:photo:2020:aux:hdrgainmap`, `urn:com:red:photo:2020:aux:hdrgainmap`). Write, demux, and strip paths preserve these payloads byte-for-byte without pixel rendering or tone mapping.
