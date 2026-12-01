# Maintained CLI

[简体中文](CLI.zh-CN.md)

Build/install with `cargo build --release -p liblivephoto-cli` or
`cargo install --path crates/liblivephoto-cli --locked`. The binary is `llp`.
Run `llp --help` for the complete options and per-operation input contract.

For explicit read-only Samsung SEF video selection, including absent/ambiguous
primary declarations, use `llp extract input.jpg --options-json '{"samsungRecordIndex":"0"}' --out new-selected`. The index is a decimal string
and refers to a validated SEF record, not a ResourceId or playback role. This
returns that original movie only; it does not repair/reassign the asset. It is
exclusive with a second input, resourceIds, still/XMP outputs, time and strict
asset-parser flags. Provider disable controls still apply. Ordinary parse/default
extract keeps rejecting ambiguity. See the vendor-selection fixture contract.

```sh
llp version
llp parse motion.jpg
llp check motion.jpg
llp metadata ordinary.heic
llp build still.jpg --movie video.mp4 --time 13/16 --target google-jpeg --out new-built
llp build still.heic --movie video.mp4 --time 13/16 --target google-heif --relabel-video-brand mp42 --out new-heic
llp build still.jpg --movie video.mp4 --time 13/16 --target oplus-jpeg --out new-oplus
llp build still.jpg --movie video.mp4 --time 13/16 --target vivo-jpeg --out new-vivo
llp build still.jpg --movie video.mp4 --time 13/16 --target vivo-pair --pair-id motionphoto00010001000000000 --out new-vivo-pair
llp build still.jpg --movie video.mp4 --time 13/16 --target xiaomi-jpeg --out new-xiaomi
llp extract motion.jpg --still --video --xmp --out new-extracted
llp agtm motion.jpg --time 13/16 --out new-agtm
llp agtm movie.mp4 --video-input --time 13/16 --out new-agtm-from-video
llp probe motion.jpg
llp xmp motion.jpg
llp demux motion.jpg --out new-demuxed
llp strip motion.jpg --out new-still
llp optimize movie.mp4 --out new-optimized
llp import-tracks destination.mp4 --movie source.mp4 --tracks 1 --out new-imported
llp remove-tracks movie.mp4 --tracks 3 --out new-removed
llp conformance still.avif --options-json '{"profile":"heif-color-2025"}'
llp conformance movie.mp4 --tracks 1,2 --options-json '{"profile":"google-video-container-1.0"}'
```

For local files larger than 32 MiB, `parse`, `check`, `extract`,
`demux` and `strip` use the bounded streaming path instead of reading the whole
file: the report carries `"streamed": true`, a probe snapshot, bounded
`videoSummary` and `layoutInvariants`, and the movie is copied in 64 KiB chunks.
Smaller files keep the established in-memory report shape.

`probe` streams a local file through `Read + Seek`: it reads bounded
header/trailer regions and reports `isMotionPhoto`, format, dialect, layout,
still/movie MIME, still/video ranges, file size and the exact `bytesRead` budget.
It never snapshots the whole file. Embed the same request in the operation
protocol with `{"action":"probe"}`.

Vendor targets are `oplus-jpeg` (OPPO/OnePlus/realme OLive JPEG),
`vivo-jpeg` (vivo single-file VCamera profile), `vivo-pair` (vivo dual-file
JPEG + MP4; requires `--pair-id`) and `xiaomi-jpeg` (Xiaomi Gallery 1.0 layout
with a nonnegative signed 32-bit microsecond timestamp). They share the same
build plan, unmapped-resource policy, readback validation and honest
`target_consumer: Unverified` state as the Google profiles. A source time that
cannot be expressed exactly in microseconds blocks the plan. The library also
exposes `TargetProfile::recommended_for_manufacturer`.

`xmp` accepts a raw XMP document or extracts the XMP packet from a supported
container (JPEG APP1, HEIF/AVIF XMP item, or SEF) before parsing. `demux` writes
a clean still and the embedded movie; `strip` writes only the clean still. Both
keep encoded still pixels, EXIF, ICC and GainMap data, remove Motion Photo XMP,
the movie and vendor trailers, and remap MPF offsets; the resulting still is not
recognized as a Motion Photo. `parse` and `check` report a container-only
`videoSummary` (duration, coded and display dimensions, rotation, video/audio
codec, brands, `moov` order and size). `check` also reports `layoutInvariants`
for single-file Android targets. Host apps keep the threshold policy.

Google JPEG, HEIC, and AVIF builds publish one container named `assetMP.jpg`,
`assetMP.heic`, or `assetMP.avif`. The `MP` suffix matches the Motion Photo 1.0
filename recommendation. `--relabel-video-brand mp42` changes only the embedded
video `ftyp` major brand, in place. It does not remux, transcode, or drop
tracks. A major brand of `qt  ` is left unchanged. The flag applies only to the
three Android targets.

Default building from separate still/movie inputs explicitly declares a parts
association. `parse` of two files validates an Apple pair unless `--parts` is set.
A mismatching Apple identifier is not silently re-associated. Exact time uses an
integer fraction; 1/3 second is refused when a microsecond representation is required.

`apple-pvt` writes a new directory whose path ends in `.pvt`:

```sh
llp build IMG_0010.HEIC --movie IMG_0010.MOV --target apple-pvt --out IMG_0010.pvt
llp parse IMG_0010.pvt
llp build motion.jpg --pair-id 11111111-2222-4333-8444-555555555555 --target apple-pvt --out motion.pvt
```

The directory contains `{stem}.heic` or `{stem}.jpg`, `{stem}.mov`, and
`metadata.plist`. The plist stores `PFVideoComplementMetadataVersionKey` as the
string `"1"`. An existing Apple pair is copied unchanged, including the MakerNote
identifier, `com.apple.quicktime.content.identifier`, and still-image-time. A
Motion Photo or `--parts` input uses the Apple pair writer. `--pair-id` injects
one identifier into the still and the movie; this library does not transcode a
JPEG still into HEIC. Unmapped resources are omitted only with `--allow-drop`,
and they are not package members. The package does not contain `report.json`;
the JSON report is stdout. `parse` and `check` read the directory. A valid
package does not establish Photos import.
Use `--dry-run` to inspect a build plan before generating files. Container/codec
transcoding is not implicit; unsupported targets/metadata/resources are diagnosed.

JPEG/HEIC/AVIF, existing Apple support, provider filters, explicit sidecar/drop
policies and supported track operations use the same library code as Rust/JNI.
`--disable-3p`, `--enable-provider`, `--strict`, source `--range OFFSET:LENGTH`,
selected resource IDs and `--options-json` are exposed. Ranges refer to the selected
snapshot and `inputRanges` preserves the enclosing file offset separately. Use `-`
for bounded stdin. Standalone AGTM explicitly requires its time; no fabricated zero.
AGTM output is metadata, not rendered pixels. No Moments construction arguments.

`conformance` is an optional read-only profile query, separate from default
preservation/check behavior. Video track IDs explicitly name primary and
optional secondary roles. Reports distinguish required violations, unsupported
facts and recommendations; they cover only their listed rules. See
[the profile boundaries](CORE_INTEGRATION.md), including AAC declarations and
the public44kHz/44100Hz ambiguity. A successful report is not decoder, complete
format or native Gallery certification.

Reports are JSON on stdout. Exit 0 means the operation/check passed; 1 means a
library/plan/check failure with details; 2 means command/I/O/publication misuse.
Generated/extracted files require `--out NEW_DIRECTORY`. The command creates a
new directory and every file with CREATE_NEW; originals and existing outputs are
never overwritten. Ordinary write failures roll back only files created by that
invocation and remove its directory only if empty; cleanup failures report the
remaining paths. `report.json` is written last. This does not promise atomic
visibility to other processes or recovery after power loss/process termination;
callers should read the report only after successful exit.
Sidecars are published beside the main result and are not native Gallery claims.

The optimizer/importer is bounded to validated standalone layouts. It reports
unreferenced media/padding and source metadata sidecars. Unsupported references,
fragmentation, segment indexes (sidx) or unknown offset contracts are explicit failures; a passing
support query is not universal MP4 compatibility. Read [the acceptance checklist](https://github.com/21Z121Z1/LibLivePhoto/blob/archive/evidence-20261030/evidence/ACCEPTANCE_CHECKLIST.md).

ICC structure queries take raw ICC data, not the enclosing image:

```sh
llp conformance profile.icc --options-json '{"profile":"icc-structure-v4.4"}'
```

The scoped report distinguishes unsupported versions from a checked4.4 envelope;
unknown/private payloads remain uninterpreted. AAC-LC/PCE and the bounded
QuickTime wave/esds subset appear in parse sample descriptions and optional
conformance checks. Full ICC/AAC rendering is not certified. Nonfragmented stz2
indexes (4/8/16-bit) now work with the bounded optimizer/import/removal contracts;
sidx/fragmented/external combinations remain failures. See
[round3 source and execution](https://github.com/21Z121Z1/LibLivePhoto/blob/archive/evidence-20261030/evidence/HANDOFF_ROUND3_20261019.md).
