# LibLivePhoto CLI

[简体中文](CLI.zh-CN.md)

Build `llp` with `cargo build --release -p liblivephoto-cli` or install it from a source checkout with `cargo install --path crates/liblivephoto-cli --locked`. Run `llp --help` for options.

```sh
llp version
llp parse motion.jpg
llp check motion.jpg
llp metadata ordinary.heic
llp extract motion.jpg --still --video --xmp --out new-extracted
llp probe motion.jpg
llp xmp motion.jpg
llp demux motion.jpg --out new-demuxed
llp strip motion.jpg --out new-still
```

## Inputs and options

- `--movie PATH` supplies the second file. Two-file `parse` checks Apple pairing, including matching identifiers. Use `--parts` to associate independent files. `build` defaults to parts for two files, or to Apple pairing for `apple-pvt`.
- Snapshot inputs are read into memory with a combined limit of 128 MiB. Use `-` for stdin or `--range OFFSET:LENGTH` and `--movie-range OFFSET:LENGTH` for bounded file reads. Reported extents are relative to the selected input bytes. `inputRanges` gives the file offsets and lengths separately.
- `--time VALUE/SCALE` takes a signed 64-bit integer and a nonzero unsigned 32-bit scale. Targets that store integer microseconds require an exact value. For example, 1/3 second blocks an Android build.
- `--strict` requires strict source parsing. `--disable-3p` disables third-party handlers. Repeat `--enable-provider NAME` to restrict which third-party handlers can run.
- `--options-json JSON` sets shared request fields. CLI flags override those fields. The subcommand sets `action`. Request JSON passed to the shared interface is capped at 1 MiB.

## Reports and files

| Exit code | Result |
| --- | --- |
| `0` | Operation passed, including `valid: true` for `check` |
| `1` | Library, build plan, or check failed. Read the stdout JSON for details. |
| `2` | Argument, I/O, or output error. Read the `cliError` JSON on stderr. |

Operations write a stdout report with `success`, `metadata`, `files`, and `inputRanges`. File entries describe names, MIME types, byte counts, and resource IDs. Byte counts and ranges use decimal strings.

Use `--out NEW_DIRECTORY` for generated files. The CLI creates the directory and each file exclusively, writes sidecars alongside the main files, and writes `report.json` last. After a write failure it removes its own new files and attempts to remove the empty directory. The error lists any failed cleanup paths. Read outputs after exit 0, since interrupted runs can leave partial files.

## Build targets

```sh
llp build still.jpg --movie video.mp4 --time 13/16 --target google-jpeg --out new-built
llp build still.jpg --movie video.mp4 --time 13/16 --target oplus-jpeg --out new-oplus
llp build still.jpg --movie video.mp4 --time 13/16 --target vivo-jpeg --out new-vivo
llp build still.jpg --movie video.mp4 --time 13/16 --target vivo-pair --pair-id motionphoto00010001000000000 --out new-vivo-pair
llp build still.jpg --movie video.mp4 --time 13/16 --target xiaomi-jpeg --out new-xiaomi
llp build still.heic --movie video.mp4 --time 13/16 --target google-heif --relabel-video-brand mp42 --out new-heic
llp build IMG_0010.HEIC --movie IMG_0010.MOV --target apple-pvt --out IMG_0010.pvt
llp parse IMG_0010.pvt
llp build motion.jpg --pair-id 11111111-2222-4333-8444-555555555555 --target apple-pvt --out motion.pvt
llp build motion.jpg --target google-jpeg --out new-built-single
```

- `google-jpeg`, `google-heif`, and `google-avif` write `assetMP.jpg`, `assetMP.heic`, and `assetMP.avif`, respectively. The suffix follows the Motion Photo 1.0 naming recommendation. `--relabel-video-brand mp42` edits the embedded video's `ftyp` major brand on these targets. The edit preserves `qt  `, the compatible-brand list, and all tracks.
- `apple` writes a still and MOV pair. `apple-pvt` writes a directory ending in `.pvt` with `{stem}.heic` or `{stem}.jpg`, `{stem}.mov`, and `metadata.plist`. The plist sets `PFVideoComplementMetadataVersionKey` to the string `"1"`. `parse` and `check` read the package as one input.
- An existing Apple pair keeps its bytes, including the MakerNote identifier, `com.apple.quicktime.content.identifier`, and still-image-time. For a Motion Photo or `--parts` input, supply `--pair-id ID` to write the same identifier into the still and movie. Pick a target matching the original still encoding.
- `preserve` copies the source. `samsung-jpeg-sef` writes direct SEF JPEG. See [Format support](FORMAT_SUPPORT.md).
- The default plan rejects unmapped resources. Choose `--sidecars` to write them separately or `--allow-drop` to record and omit them. For `.pvt`, use `--allow-drop` when omission is intentional, or `apple` to retain sidecars. A `.pvt` report goes to stdout outside the package.
- Without `--movie`, a single Motion Photo or `.pvt` input builds with the default `inputKind` (`"single"`); pass `--parts` with an explicit association or `--movie` to build from separate still and movie parts.
- For non-dry-run builds, `metadata.resourceReport` and `report.json` record one final disposition per resource (`Dropped`, sidecar `Preserved`, `Rewritten`, or `Preserved`) after execution. `strip` and `build` keep a JPEG still's declared and MPF-referenced auxiliary items and only retain an XMP `Item:Padding` gap when its trailing bytes are all-zero fill of the declared length; non-zero bytes inside `Item:Padding` (such as embedded SEF records or a second video) are excluded and `Item:Padding` is set to `0`.

- `--dry-run` returns the conversion plan, including blockers and resource dispositions, before writing any media.

## Extract media and metadata

```sh
llp extract input.jpg --options-json '{"samsungRecordIndex":"0"}' --out new-selected
llp agtm motion.jpg --time 13/16 --out new-agtm
llp agtm movie.mp4 --video-input --time 13/16 --out new-agtm-from-video
```

- `extract` defaults to still, video, and XMP. Use `--still`, `--video`, and `--xmp` to narrow the selection or `--resources IDS` for a comma-separated list of resource IDs in output order. Missing optional XMP is listed under `unavailable`.
- `samsungRecordIndex` selects one original video by its zero-based SEF directory index, a nonnegative decimal string. Use it with one input and the original video output. It conflicts with `--parts`, `--resources`, still/XMP output, `--time`, and `--strict`. Enable a Samsung provider. Default SEF parsing and extraction require an unambiguous primary. See [selection fixtures](../fixtures/vendor-selection/).
- `metadata` inspects source blocks. `extract-metadata --blocks IDS` copies full blocks selected by comma-separated indices. `classify-metadata` classifies a serialized collection and returns `verifiedMotion: false`. The same request schema is used by [Java/JNI and other bindings](NATIVE_SDK.md).
- `agtm` extracts binary sample metadata at the source photo time or explicit `--time`. With `--video-input`, `--time` is required.

## Track operations

```sh
llp track-summary movie.mp4
llp optimize movie.mp4 --out new-optimized
llp import-tracks destination.mp4 --movie source.mp4 --tracks 1 --out new-imported
llp remove-tracks movie.mp4 --tracks 3 --out new-removed
```

The remuxer edits supported self-contained, nonfragmented MP4/MOV layouts, including `stz2` indices with 4-, 8-, or 16-bit sizes. It rejects top-level `sidx`, external media references, and unknown offset layouts. Reports describe track mappings, retained or discarded media and padding, and any source metadata sidecars. `--compact` opts into discarding unreferenced media.

## Conformance profiles

```sh
llp conformance still.avif --options-json '{"profile":"heif-color-2025"}'
llp conformance movie.mp4 --tracks 1,2 --options-json '{"profile":"google-video-container-1.0"}'
llp conformance profile.icc --options-json '{"profile":"icc-structure-v4.4"}'
```

`conformance` runs read-only checks on one input. For video, `--tracks` names the primary track followed by an optional distinct secondary track. The report lists `checkedRules` and issues of kind `Violation`, `Unsupported`, or `Recommendation`. Violations and unsupported required facts make the query fail.

Pass raw ICC bytes to `icc-structure-v4.4`. It checks the 4.4 envelope and reports unsupported versions, retaining unknown and private payloads as raw data. Inspection and video profile queries expose AAC-LC/PCE channel declarations and supported QuickTime entry-version 0/1 `wave`/`esds` forms. Profile rules, including the published AAC 44 kHz/44100 Hz wording, are documented in [Core integration](CORE_INTEGRATION.md).

`xmp` accepts raw XMP and JPEG, HEIF, AVIF and SEF containers. `demux` / `strip` remove motion metadata and video without re-encoding the still, preserving GainMap, EXIF and ICC and remapping MPF. `parse` / `check` provide container-level `videoSummary`; `check` also provides `layoutInvariants`. Threshold policy belongs to the host.

`llp probe` uses `Read + Seek`, reporting recognition, format, dialect, ranges, file size and `bytesRead`. Supported local single-file `parse`, `check`, `extract`, `demux` and `strip` requests above 32 MiB use the streaming path and report `streamed: true`; video copying uses 64 KiB chunks. Streaming reports differ from snapshot reports and do not support arbitrary resource ID selection.

Vendor targets `oplus-jpeg`, `vivo-jpeg`, `vivo-pair` and `xiaomi-jpeg` require a JPEG still; `vivo-pair` requires `--pair-id`. Xiaomi uses a nonnegative signed 32-bit microsecond timestamp. Device Gallery acceptance remains `Unverified`.

Xiaomi JPEG requires a known time to be exactly representable as nonnegative i32 microseconds; unknown time becomes zero and is reported as generated, not exact preservation. OPlus and vivo single-file targets use their XMP time contracts without Xiaomi's i32 cap. The vivo pair uses the default frame-index mapping and reports quantization or synthesized cover time. Independent auxiliary resources follow `Reject`, `PreserveSidecars` or `DropExplicitly`.
