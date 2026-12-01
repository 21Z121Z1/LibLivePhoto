# Format support

[简体中文](FORMAT_SUPPORT.zh-CN.md)

Statuses refer to the contracts below. A vendor name does not establish device support.
The maintainer has completed device verification; the tables retain their
automated-evidence scope. See the [device record](COMPATIBILITY.md#device-verification)
for the distinction between that completion and per-format published coverage.

| Contract | Read | Write | Structural validation | Original consumer |
| --- | --- | --- | --- | --- |
| Android 1.0 JPEG directory | Real fixtures | Round-trip, media and time comparisons | Tests and malformed cases | Unverified |
| Android HEIF `mpvd` | Real fixtures | Append-only metadata; item and time comparisons | Tests and malformed cases | Unverified |
| Android AVIF `mpvd` | Synthetic contracts and one generated AVIF/reference comparison | Append-only metadata; unchanged encoded item/video/time | Reference reparse and independent still decode | Unverified |
| Apple JPEG/HEIF + MOV pair | Original iPhone 15 pair and generated fixtures | Pairing metadata; exact timeline; media comparisons | Pairing and supported timed metadata | Unverified |
| Apple `.pvt` directory | One still, one MOV, and the version-1 XML plist | Packages a validated JPEG/HEIC pair; an existing pair keeps its bytes | Member, plist, and pairing checks | Unverified; structure is not Photos import |
| Legacy Google MicroVideo | Synthetic contract tests | Android conversion and source copy | Bounds and directory checks | Unverified |
| OPlus ColorOS 15/16 JPEG | L2-Gallery JPEG probe and L3-Fixture single- and dual-stream files | Source copy, Android conversion, or experimental OPlus JPEG | LPEX, APP order, MPF references, GainMap and XMP tests | L4-Device editor playback for SDR and UltraHDR output |
| Oplus OpCamera/JXRS provider layouts | Synthetic same-input reference cases; HEIC declarations distinguished from video | Source copy or standard target with explicit unmapped-resource policy | Plain/short/checksum/JSON-directory framing and typed fields; checksum bytes retained without claiming verification | Unverified; original LPEX corpus does not establish these variants |
| Samsung SEF 106/107 | Original direct and pointer records, including versionless HEIF | JPEG direct SEF with no known time; explicit unmapped policy | Directory and malformed tests | Unverified |
| Xiaomi Android-style Live Photo | L2-Gallery probes and L3-Fixture JPEG files | Standard Android JPEG writer | Standard directory, legacy timestamp range and GainMap tests | Device acceptance UNKNOWN |
| vivo Android JPEG and dual-file pair | L2-Gallery metadata paths and L3-Fixture JPEG files | Android target or experimental vivo single-file, minimal pair and reference pair writers | Pair identifier, trailer and UUID ranges, transfer, XMP and EXIF Tag 700 tests | Device acceptance UNKNOWN |
| CameraAlbum55 footer | Synthetic/static contract only | No native writer | Exact framing, limits, raw JSON and malformed declarations | Unverified; no original-device corpus |
| vivoMediaEStream / vivoMediaExtInfo UUIDs | Two independent originals,31 opaque streams each; ftyp-first contiguous snapshots with bounded ordered extraction and footer framing | Original movie bytes or experimental vivo UUID writer | Stream/directory/framing extents, sizes, duplicate-key reporting and malformed/budget checks | Unverified; keys/tags are not decoded stream roles or native-album evidence |
| Xiaomi and vivo portrait or depth | UNKNOWN stream roles and associations | Source preservation or explicit sidecars | Byte preservation tests | Device acceptance UNKNOWN |
| HarmonyOS MovingPhoto | Platform API researched | Caller-owned platform integration | No private on-disk contract claimed | Unverified |
| Honor JPEG `LIVE_` footer and backward TLV | L1-SDK JPEG trailer contract. Synthetic 20-, 40- and 60-byte cases | Source copy or standard Android JPEG with explicit sidecars | Trailer lengths, video ranges and trim cleanup | Gallery acceptance UNKNOWN |
| Huawei JPEG `LIVE_` footer | Shared L1-SDK 40-byte fallback. CameraKit layout UNKNOWN | Source copy or standard Android JPEG with explicit sidecars | Trailer lengths and video ranges | Gallery acceptance UNKNOWN |
| Meizu legacy JPEG and Android directory | L1-SDK names and video bounds. Synthetic cases | Standard Android JPEG writer | Legacy cover selection, bounded video and stale XMP removal | Gallery acceptance UNKNOWN |
| ZTE Android directory | L1-SDK container fields. Synthetic cases | Standard Android JPEG writer | Video MIME, exact time and byte-identical repeated saves | Gallery acceptance UNKNOWN |

Google Photos playback is not a row in this table. The writer follows Motion Photo 1.0 container rules for JPEG, HEIC, and AVIF. A static read of one Photos APK shows a narrower HEIC locator and no traced AVIF motion path. See [Compatibility](COMPATIBILITY.md).

Fixtures do not cover all firmware, modes, codecs or metadata encodings. Strict mode
requires the implemented standard contract or explicit Apple pairing. Compatible
mode can use a valid SEF directory when the Android directory is not usable.
Forensic mode reports recovered provenance and does not invent a timestamp.

L2-Framework observation. The Apple reader resolves a declared `mebx` marker
in its media timeline. It projects the marker through the supported unit-rate
media edit and empty edit. Without an edit list, it returns the media time.
Other timed metadata layouts and fragmented movie remux remain outside this contract. Large files require an increased input budget; streaming
random-access parsing is not implemented.

Google's Oplus JXRS checksum/JSON-directory cases and pure OpCamera XMP have
bounded synthetic/reference coverage, independently of the original ColorOS
LPEX corpus. Checksum semantics and native Gallery compatibility remain open.
The role of OPlus stream 2 remains UNKNOWN. See the
[current source/test map](https://github.com/21Z121Z1/LibLivePhoto/blob/archive/evidence-20261030/evidence/SOURCE_TEST_MAP.md) and
[five-vendor evidence matrix](https://github.com/21Z121Z1/LibLivePhoto/blob/archive/evidence-20261030/evidence/VENDOR_RESEARCH_20261019.md).

The [vendor contracts](evidence/contracts/vendors/) record the evidence and the
test for each implemented byte rule. `TargetProfile::OplusJpeg`, `VivoJpeg`,
`VivoPair` and `XiaomiJpeg` are available in the default build alongside the
standard targets, with `TargetProfile::recommended_for_manufacturer` providing
an explicit routing helper; `experimental-vendors` remains as a compatibility
feature alias. `strip_to_still` also clears the OPlus `EXIF UserComment` olive
bit (`0x800000`) while preserving other HDR/ProXDR tagflag bits.

Android JPEG, HEIF and AVIF writers publish the Google camera namespace with
the `GCamera:` prefix. Still-only XMP uses `GCamera:MotionPhoto="0"`. Readers
resolve the camera namespace by URI, so `Camera:`, `GCamera:` and custom document
prefixes remain readable. `llp check` reports a `layoutInvariants` object for
single-file Android targets: movie EOF alignment, trailing undeclared bytes,
GainMap and MPF ordering, and Motion Photo / legacy MicroVideo mixing.

A bounded streaming path is available for large files. `llp probe` and
`probe_reader` read only header and trailer regions and report the exact byte
budget. Streaming `extract_video_to`, `demux_to` and `strip_to_still_to`
copy the movie in fixed 64 KiB chunks. The streaming file budget is independent
from metadata memory budgets: XMP is capped at 4 MiB, `moov`/`meta` reads have
their own caps, and no code path loads the complete movie or `mdat`.

The repository contains synthetic test vectors and hashes of external originals.
It does not redistribute the external photos or proprietary components.

Round3 adds optional ICC4.4 envelope checks, AAC-LC PCE channel declarations and
entry-version0/1 wave/esds inspection, plus one nonfragmented index alternative:
stz2 widths4/8/16. These are bounded syntax/preservation contracts, not full ICC/
AAC semantics, colour/audio rendering or native Gallery support. See
[exact scope and execution](https://github.com/21Z121Z1/LibLivePhoto/blob/archive/evidence-20261030/evidence/HANDOFF_ROUND3_20261019.md).

Round4 verified source **bd6f85b4a75201e6ed06154dbe6b70b5dd0a38f7** passed
all three workflows/eight jobs, including 42 new syntax/byte/time/error vectors
at every applicable native, mobile and actual browser entry. See the
[handoff](https://github.com/21Z121Z1/LibLivePhoto/blob/archive/evidence-20261030/evidence/HANDOFF_ROUND4_20261019.md),
[terminal receipt](https://github.com/21Z121Z1/LibLivePhoto/blob/archive/evidence-20261030/evidence/platform-bd6f85b.json) and
[remaining boundaries](https://github.com/21Z121Z1/LibLivePhoto/blob/archive/evidence-20261030/evidence/REMAINING_WORK.md). That historical receipt left native Gallery/Photos and full ICC/AAC/rendering/device
compatibility unverified or partial. The current maintainer-reported device status is
recorded in [Compatibility](COMPATIBILITY.md#device-verification).
