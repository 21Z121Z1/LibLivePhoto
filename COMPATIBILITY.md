# Compatibility and conversion

[简体中文](COMPATIBILITY.zh-CN.md)

## Device verification

The maintainer reported device verification complete on 2026-11-06. The detailed
device, OS/Gallery and per-operation matrix has not been published. This completion
does not assign a result to an unspecified device or every table row.

The tables below describe automated evidence. Their consumer fields reflect the
published per-format record, not a requirement to repeat the maintainer's tests.
Runtime reports retain `Unverified`: the library cannot infer device acceptance
from a file's structural checks. Add the existing device results here when the
specific coverage is available; do not infer it from CI.

## Vendor admission rules

- L2-Gallery observation. ColorOS Gallery 17024084
  `JpegOLiveReader.b` checks the first Adobe XMP APP1 packet. It requires
  `MotionPhoto=1` and rejects a `MicroVideoVersion` declaration.
  `oplus_gallery_jpeg_probe` applies this check.
- L4-Device observation. The ColorOS editor played experimental SDR and
  UltraHDR JPEG output. Album-grid recognition is UNKNOWN.
- L2-Gallery observation. Xiaomi Gallery 4.3.1.15-global
  `XmpHelper.isGoogleMotionPhoto` requires a nonnegative signed 32-bit cover
  time in microseconds. `xiaomi_legacy_gallery_jpeg_probe` applies this
  check. The Android reader uses signed 64-bit time and accepts the standard
  `-1` sentinel for unknown time.
- L2-Gallery observation. vivo Gallery 11.0.6.9 `z60/n.c` transfers selected
  still metadata to movie UUID boxes. The experimental writer uses the movie
  entry when both files declare the same stream key.
- L1-SDK observation. Meizu `SaveLivePhoto.setLivePhotoXmpInfo` declares
  eight padding bytes. Its JPEG copy path emits none. The Android writer uses
  the padding present in the input.
- L1-SDK observation. ZTE `xme.c.c` writes zero for a negative requested time.
  The standard writer uses `-1` for unknown time.
- UNKNOWN. OEM Gallery acceptance for Honor, Huawei, Meizu and ZTE.
  The library uses the standard Android JPEG writer for conversion.

See the [vendor source records and tests](evidence/contracts/vendors/).

For an experimental vivo reference pair, create a `VivoPairProfile` from
a reference JPEG and MP4. Pass the profile and a caller-selected frame index
to `write_vivo_pair`. The writer uses the reference footers as defaults and
keeps source values for unknown fields. Clear `stream_box` on the profile to
write a pair with just the reference footers. The caller supplies the frame
index. The output report records whether the sample payloads changed.

## Conversion policy

Read, write, validation and target-consumer status are separate fields.
Runtime reports use `Unverified` for target consumers. A successful parser or
writer does not establish Camera, Gallery, Photos, editing or device acceptance.

`TargetProfile` selects source preservation, Android JPEG, Android HEIF/AVIF, Apple
pairing, or the limited Samsung JPEG SEF contract. `WritePolicy` selects pairing
identity and the treatment of unmapped resources. No writer transcodes media.

Android writers publish the Google camera namespace with the `GCamera:` prefix.
Readers resolve the namespace by URI, so `Camera:`, `GCamera:` and custom
document prefixes remain readable; tests cover each form. A written single-file
movie stays at end of file, and written GainMap and MPF data precede it.
`llp check` reports these facts as `layoutInvariants`. A vendor source that
declares extra resources after the movie keeps `videoAtEndOfFile=false` and
remains an accepted source rather than a rewritten output.

Streaming entry points (`probe_reader`, `extract_video_to`, `demux_to`,
`strip_to_still_to` and `parse_movie_info_reader`) return the same bytes as the
in-memory paths; they only change the read pattern and the file-size budget.
`probe` reports `bytesRead` so a host can audit the bounded reads. The Android
service keeps its legacy 32 MiB byte-snapshot limit and adds a 2 GiB descriptor
streaming path; neither limit changes the metadata safety budgets.
A JPEG/HEIF container change reports `TranscodeRequired` and blocks execution.

The default policy rejects resources without an evidenced native mapping.
`PreserveSidecars` retains exact resource bytes and reports that the target's native
graph cannot express them. `DropExplicitly` records the drop. Sidecar preservation
does not imply that a Gallery can use the auxiliary resource.

Reports distinguish preserved, rewritten, generated, unmapped, dropped and
transcode-required resources. Preservation evidence names the property that was
compared: complete source bytes, video container bytes, encoded media payloads,
exact presentation time or extracted resource bytes. Do not promote this evidence
to a claim about all vendor semantics.

Apple conversion requires an explicit pairing identifier and known exact time.
New Apple still identifiers must contain at least four ASCII characters and
exclude NUL. L2-Framework observation. ImageIO misreads short identifiers in
the inline big-endian MakerApple Tag 17 field.
Android conversion requires an exact integer microsecond timestamp when time is
known. No writer silently rounds time. The Samsung SEF writer currently requires
unknown time; a source with known time must use another target or source copy.

Before device verification, bind evidence to the original sample digest, device,
OS, Camera and Gallery versions, output digest and active writer policy. Verify
recognition, playback, selected video, cover time, auxiliary use, edit/save/export
and resource survival separately. A transferred filename or UI badge is insufficient.

Missing portrait samples prevent a mapping of Xiaomi `depthMotionPhoto`, depth
payload and subvideo relationships. Missing original vendor components and devices
prevent consumer acceptance claims. These are external evidence gaps, not parser
successes or implied support.

## Cross-format execution contracts

The public `plan` and `execute` APIs accept resources from every implemented reader.
The following limits apply before an OEM acceptance claim is possible.

| Source | Target profile | Automated evidence | Native consumer |
| --- | --- | --- | --- |
| Android JPEG, including evidenced ColorOS 15/16, Xiaomi and vivo files | Apple pair | Original fixtures; encoded movie payload and exact time comparisons; explicit sidecars for unmapped resources | Unverified |
| Android HEIF and evidenced Samsung HEIF | Apple pair | Original fixtures; image item and encoded movie payload comparisons | Unverified |
| Apple JPEG pair | Android JPEG | Synthetic Android → Apple → Android → Apple; unchanged video container on the Android leg, exact time and encoded media comparisons | Unverified |
| Apple HEIF pair | Android HEIF | Existing HEIF writer; only times exactly expressible in integer microseconds are executable | Unverified |
| Parsed JPEG with no known presentation time | Samsung JPEG SEF | Bounded SEF direct-record writer and contract tests | Unverified |
| Any implemented reader | Original source | Complete source byte comparisons | Does not establish cross-vendor recognition |
| Parsed JPEG resources | Experimental OPlus JPEG | EXIF tag flags, XMP, MPF, GainMap and motion byte comparisons | L4-Device ColorOS editor playback |
| Parsed JPEG resources | Experimental vivo single file or minimal pair | Footer, stream box, Tag 700 and repeated-save checks | Device acceptance UNKNOWN |

An Apple time such as 1/3 second cannot be expressed exactly in Android integer
microseconds. The Android plan blocks it even when sidecars or explicit drops are
allowed. Those policies do not authorize changing a known time. A still-container
change also blocks until the caller supplies transcoded input. No codec backend,
HDR conversion, implicit timestamp rounding or vendor field inference runs here.

The Android directory declares the supported movie container's MIME type from its
`ftyp` major brand. A `qt  ` movie uses `video/quicktime`; the MP4 profile uses
`video/mp4`. JPEG and HEIF writers retain the movie bytes. Synthetic QuickTime
round trips and an HEIF-still fixture contract check the actual XMP value, movie
bytes and exact time. A successful BMFF parse alone does not prove codec or
Gallery compatibility. The permitted types are defined by the official
[Motion Photo 1.0 MIME table](https://developer.android.com/media/platform/motion-photo-format#item-mime-type-values).
The Android targets currently validate container, resource and time structure.
They do not establish the specification's video codec or AAC channel/sample-rate
requirements. A static read of Google Photos 8.0.0.1011730683 (versionCode
52642432) is not device playback. In that APK, JPEG motion detection reads an
APP1 Adobe XMP packet; HEIC detection requires major brand `heic`, one
`meta/iinf` `mime` item whose content type is `application/rdf+xml`, and a final
top-level `mpvd`. That HEIC scan returns the first `application/rdf+xml` `infe`
and does not follow `cdsc`. The HEIF XMP writer places the primary item's XMP
`infe` first among those items. It keeps item IDs and the other XMP items'
`iref` links. The APK's HEIC video locator accepts major brands `mp42` and `qt  `
only. The same APK's traced local scanner and player have no AVIF Motion Photo
branch. `google-avif` follows the container rules and does not claim Photos
playback. Default builds keep the video bytes. `relabel_video_major_brand` /
`--relabel-video-brand mp42` is an in-place major-brand edit for the HEIC
locator; it does not add `mp42` to the compatible-brand list and does not remove
PCM or auxiliary tracks. A still whose major brand is not `heic` (for example
`mif1`) is not relabeled. Legacy `MicroVideo=1` is removed when the Android XMP
packet is rewritten, because that APK prefers the legacy offset over the
directory. New HEIF/AVIF XMP items use `infe` version 2 when the item ID fits in
16 bits. Primary `Padding` is the actual `mpvd` header length (8, or 16 when the
box uses a 64-bit size). A sample-entry extension that is not a box list is
reported as unsupported layout, not as overlapping Motion Photo ranges. The `google-*` example names select these directory writers; they
do not certify full Google codec conformance or Google Photos acceptance. Callers
can use `plan_with_capabilities` to enforce a caller-declared sample-entry, AAC
object-type, channel and sample-rate contract. Unknown AAC configuration blocks
that stricter plan. The default `plan` retains its container/resource contract;
neither API proves codec decodability or a device profile. See [integration](CORE_INTEGRATION.md).

`cargo run -p liblivephoto --example convert -- PROFILE NEW_OUTPUT_DIR STILL
[MOVIE] [--pair-id ID] [--sidecars|--allow-drop]` is a complete standalone consumer.
Profiles are `preserve`, `google-jpeg`, `google-heif`, `google-avif`, `apple` and
`samsung-jpeg-sef`. The example prints the plan before execution, validates output
through the library's reader, and publishes only into a new directory. It rejects
unmapped resources by default. Sidecars are separate files with resource IDs;
`report.txt` describes their disposition. A new Apple pair requires a caller-owned
unique pairing identifier. The example is not an atomic production publisher.
`llp build --target apple-pvt` publishes that pair as a `.pvt` directory with the
version-1 complement plist. The package structure is not Photos import.

Device acceptance must record the source and output SHA-256, target profile and
policy, device, OS, Camera and Gallery versions. Record recognition, playback,
cover display, cover selection, edit, save and export independently, then repeat
resource/time/HDR checks on exported files. Until such a run exists, each field
remains unverified. The example and all CI jobs provide structural evidence only.
