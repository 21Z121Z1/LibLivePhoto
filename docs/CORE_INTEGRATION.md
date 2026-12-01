# Core integration

[简体中文](CORE_INTEGRATION.zh-CN.md)

Use the Rust API to inspect a source, extract its resources, or plan a conversion. The [asset model](ASSET_MODEL.md) defines resource IDs, extents, and exact time. See [format support](FORMAT_SUPPORT.md) for input layouts and target profiles.

## Inputs and outputs

| Entry point | Input |
| --- | --- |
| `parse(Input, options)` | Borrowed byte slices. |
| `open(PathInput, options)` | Bounded snapshots from paths. `PathInput::Parts` associates a still and a movie explicitly and accepts caller-supplied exact time. |
| `open_file(FileInput, options)` | Ranges of open regular files, for a single input, an Apple pair, or caller-declared parts. A `FileRange { file, offset, length }` must be nonempty and fit in the file. |
| `open_fd(BorrowedFd, offset, length, options)` | On Unix, a duplicated descriptor with positional reads. The caller retains ownership and its current position. |

All resource extents are relative to the snapshot. The input budget covers both parts before allocation. Keep contents stable while reading. A file that shrinks during a snapshot causes an I/O error. On Windows, `open_file` restores the file position after `seek_read`. Synchronize other work on the file or its clones with that call. Other platforms report unsupported positional input.

`extract` writes original resource bytes to any Rust `Write`, including a descriptor-backed file. `plan(...).execute()` returns `ComposedAsset` buffers and reports. Use those buffers for file output and any caller-managed atomic replacement. `still_bytes()` returns the still container and embedded auxiliary data.

`xmp_bytes()` returns the primary XMP packet as stored. JPEG borrows the packet after its APP1 identifier. HEIF and AVIF assemble bounded item extents. `None` means the packet is absent. Malformed or ambiguous XMP returns an error. The metadata resources can also be extracted individually.

## Conversion and sample descriptions

Choose a target with the source still encoding. `AndroidHeif` uses HEIC and `AndroidAvif` uses AVIF. Both append `mpvd` after rewriting metadata. Apple pairing accepts the JPEG or HEIF still. The caller supplies a converted still for an encoding change. Android timestamps must be exactly representable as integer microseconds, regardless of the policy for unmapped resources. A time of 1/3 second blocks the plan.

The default Android plan keeps the video bytes. `ConversionPlan::relabel_video_major_brand` can change the embedded `ftyp` major brand to `mp42` in place. A `qt  ` major brand stays unchanged. Compatible brands, tracks, and sample offsets are preserved. See the [CLI reference](CLI.md#build-targets).

`sample_descriptions()` and `inspect_video_sample_descriptions()` inspect embedded and standalone MP4/MOV sample descriptions under cumulative budgets. They report track IDs, sample-entry FourCCs and coded dimensions, `tkhd` matrices, raw codec and HDR properties, and audio entry version and sample size. Extensions outside the supported box-list layout return `UnsupportedLayout` with `sample entry extensions are not a box list`.

The AAC AudioSpecificConfig supplies object type, sample rate, and channels. It is reported alongside the audio fields in the sample entry.

- For AAC-LC with channel configuration zero, the bounded Program Config Element (PCE) counts front, side, and back single- and channel-pair elements and low-frequency elements. Data and coupling elements are recorded separately. The decoder retains raw config and comment bytes and declared tags.
- The supported PCE allows an explicit no-SBR sync suffix. Core-coder dependencies, GA extensions, PCE for non-LC or with SBR present, and unfamiliar trailing syntax report unsupported.
- QuickTime `mp4a` entry versions 0 and 1 support direct `esds` or one bounded `wave` with a matching `frma`, one `esds`, and a final null marker. A zero `mp4a` marker is optional. Conflicting or mixed descriptors, unfamiliar children and `esds` versions, QuickTime v2, and codec VUI/SEI interpretation fall outside this parser.

Pass `MediaCapabilities` to `plan_with_capabilities` to enforce the host's accepted codecs and audio parameters. For example, a host can allow `avc1` and `hvc1`, AAC object type 2, up to two channels, and 44.1 or 48 kHz. Every sample description must satisfy that contract. Known differences block the plan with `TranscodeRequired`. Unknown AAC declarations or unreadable `esds` produce an unmapped-resource blocker. The default `plan` preserves the complete source movie, including original AAC syntax. Later non-PCE AAC syntax is retained as raw bytes.

## Conformance profiles

For read-only profile checks through CLI, C, or JNI, pass one input. A Motion Photo caller can extract its original movie for the video profile or use the Rust method.

```sh
llp conformance STILL.avif --options-json '{"profile":"heif-color-2025"}'
llp conformance VIDEO.mp4 --tracks 1,2 --options-json '{"profile":"google-video-container-1.0"}'
```

`validate_google_video_container` and `MotionPhoto::google_video_conformance` check listed Google Motion Photo 1.0 declaration, track count, association, and order rules. The first track ID names the primary and an optional distinct second ID names the secondary. Unknown roles or unsupported declarations require caller action. `Violation` and `Unsupported` make `checked_rules_satisfied()` false and the operation's `success` false. `Recommendation` entries remain visible. Use these profile checks separately from the default structural `check`. On Android, call the profile through in-app JNI.

The secondary-frame correspondence recommendation uses exact rational CTS after supported edits. An exact match is required for a corresponding frame. Sample dimensions are reported as observed. The AAC sample-rate rule uses 48,000 Hz, 96,000 Hz, and the literal 44,000 Hz. It reports 44,100 Hz as `Unsupported` because the published wording says 44 kHz. The caller can permit 44,100 Hz in its own capability plan. Supported LC/PCE and `wave` declarations participate in the check.

## Display and color metadata

`still_metadata()` returns raw EXIF orientation, orthogonal transforms for the eight EXIF orientations, and separate HEIF `irot`/`imir` declarations. Coordinates are x-right and y-down. `imir` axis 0 swaps top and bottom, and axis 1 swaps left and right. The caller chooses the order for combining transforms and applying crops or arbitrary movie matrices. Absent and unknown values, including EXIF value zero, remain distinct from a declared identity.

ICC profiles remain byte sequences, and CICP primaries, transfer, matrix, and range remain separate fields. Transfer 16 denotes signaled PQ, and transfer 18 denotes signaled HLG. Color declarations can be absent or uninterpreted. HEIF writes retain primary property order, unknown properties, codec configuration, and raw HDR metadata.

Pass extracted or reassembled ICC bytes to `inspect_icc_structure`. It borrows the profile and tag extents relative to byte zero. `validate_icc_structure` and the `icc-structure-v4.4` operation check selected ICC.1:2022 header fields, declared length, and tag topology, including fully shared extents and padding. The check accepts up to 16 MiB and 4,096 tags, reports other versions as `Unsupported`, and retains private tags as raw bytes. Date, class, PCS, required tags, profile ID hashes, and LUTs are outside the structural profile. Writers keep the source profile bytes.

HEIF payload reads support self-contained construction methods 0 and 1, and reject method 2 and external item sources. Append-only metadata replacement retains absolute item data in the old `meta` payload and keeps method 1 ranges inside their `idat`. The assembler checks 4,096 extents and 16 MiB of referenced payload before copying.

`validate_heif_color_information` and `MotionPhoto::heif_color_conformance` check the counts in ISO/IEC 23008-12:2025 § 6.5.5, ICC/`nclx` pairing, and paired primaries and transfer declarations with value 2. The checker merges supported associations across `ipma` boxes and reports repeated associations and unsupported types or layouts. Callers can require the result before publication. Ordinary conversion preserves the declarations and compares metadata after rewriting.

The HEIF color profile limits items, properties, association rows and issues to 4,096 each, associations to 65,536, and referenced `colr` data to 16 MiB. Still metadata inspection checks up to 4,096 primary associations and 16 MiB of their payloads. Repeated references count toward the limits. A plan reports inspection errors before writing. `StillDisplayMetadataEqual` and `StillColorMetadataEqual` record the post-write comparisons alongside encoded-media and exact-time checks.

## Vendor metadata and selection

`MetadataEngine` reads ordinary JPEG, HEIC, and AVIF block and header extents, raw metadata, and provider declarations. It handles supported equivalent namespace prefixes and ordinary HEIF XMP without `mpvd`. Provider filters use `disableThirdParty` and the enabled-provider list. Classifying a saved collection clears its source verification. Memory, paths, file ranges, Unix descriptors, and the `metadata` operation use the same provider controls. Extract complete blocks from the original source under the extraction budget.

`inspect_samsung_videos` inventories declared SEF video records. Explicit selection copies the chosen original video container. The vivo consistency report describes still and movie declarations and retains uninterpreted timing. See the [format guide](FORMAT_SUPPORT.md#vendor-extensions) and [CLI selection](CLI.md#extract-media-and-metadata).

`inspect_camera_album_footer` reads the terminal CameraAlbum record observed in two independent vivo originals. It exposes original JSON and byte ranges, integer declarations, and agreement between the envelope and JSON IDs. The parser checks size, nesting, and duplicate keys. `rawJson` preserves the original number spelling, including the `imageTime` integer. The `camera_album` provider exposes an extractable `camera-album.footer` block. The separate 55-byte variant with `length2=2` has static and synthetic coverage.

`inspect_vivo_media_extensions` and `MotionPhoto::vivo_media_extensions` require a complete contiguous BMFF input starting with `ftyp`. They inspect top-level `vivoMediaEStream` and `vivoMediaExtInfo` UUIDs. Both measured originals have 31 streams. The API borrows payloads and reports ordered keys, opaque encoding tags, directory and framing extents, duplicates as separate records, and the CameraAlbum footer. Unknown tags, footer time units, and capture-pair uniqueness remain uninterpreted.

The Rust method's ranges are relative to the movie. The `vivo_media` provider maps `vivo.stream-payload`, directory, and footer blocks to the source snapshot through the same metadata adapter used by paths, descriptors, and C/JNI. Malformed optional metadata yields diagnostics and the original trailer stays extractable. The parser requires at most one of each known UUID. It allows up to 256 MiB of input, 65,536 top-level boxes, 4,096 streams and 16 MiB of stream payload. Metadata collections keep their 4,096-block and 16 MiB aggregate budgets.

## Timed metadata

`agtm_at(MediaTime)` selects original AGTM sample bytes, track and sample IDs, the presentation interval, and decoded version-0 baseline fields. The parser uses validated sample tables, `ctts`, and explicit `it35`/T.35 signaling. Unit-rate edits map empty, trimmed, and repeated segments into movie time, clipping intervals at the boundaries while retaining source sample IDs and payloads. The reader selects one sequential edit before scanning the declared samples and applies aggregate extraction budgets. Missing samples give an empty vector. Edits and query times must convert exactly to track ticks. Fragmentation, other edit rates, overflow, unsupported versions, truncated fields, and nonintegral time conversions return errors.

`decode_agtm` reads all version-0 alternate-image rules, common and independent curves and mixes, x/y coordinates, explicit or PCHIP slopes, angles, tangent slopes, mode selectors, and custom chromaticities. The pinned reference ignores the six encoded mix coefficients. The Rust decoder keeps the original integers, unknown selectors, complete raw bytes, and unknown trailing bits. `reference_json()` projects the first rule, and `details_json()` includes all rules. For a standalone MP4 or MOV, use `extract_agtm_from_video`.

`decode_video_metadata` and `extract_video_metadata` read existing Google scoring and stabilization descriptors. They preserve exact times, raw and unknown bits, and semantic issues. Nine same-input vectors compare the decoder results against the pinned reference. `metadata_packets` returns decode-order raw packets and composition offsets on the pre-edit track timeline, including under unsupported edit rates. `extract_video_metadata` validates payload timestamps as declared movie times and compares them to XMP without applying the metadata track's edits or composition offsets.

Use `project_scoring_media_times` for caller-declared pre-edit video CTS. Name the primary and high-resolution video tracks separately. The query matches exact source CTS including `ctts` and projects the sample indices through unit-rate edits. It retains raw score bits, returns sorted movie times for all repeated occurrences, and distinguishes trimmed and unspecified results. Missing matches, other edit rates, overflow, fragmentation, nonintegral microseconds, and aggregate budget overflow fail.

## Remux operations

`remux::remove_metadata_tracks(movie, ids)` takes unique metadata track IDs. It validates tracks before and after appending an active `moov` and lists removed and retained tracks. Unreferenced sample bytes stay in `mdat`. The operation rejects fragmented or indexed movies, track references, and unsupported movie-level boxes. Standard extraction and Motion Photo builds retain metadata tracks, including AGTM.

`remux::import_tracks`, `remove_tracks`, `optimize`, `optimization_support`, and `track_summary` cover general remux. Rewrites promote or relocate chunk offsets, keep encoded samples and exact timing, assign unique imported IDs, and report metadata sidecars and discarded bytes. Compaction is opt-in. The supported nonfragmented tables use `stsc` and `stco` or `co64`, and either `stsz` or version-0 `stz2` with 4-, 8-, or 16-bit sizes. Rewrites keep packed `stz2` sizes and require self-contained `mdat`. Fragmentation, segment indexes, external references and unknown offset layouts are rejected. The reference comparisons exercise H.264 B frames, AAC, Apple metadata and `hvc1`. [Remux comparison script](../scripts/mp4_differential.py)

## Consumer integration

- Match `PathInput::Parts` when handling every input variant. Use fallback arms for non-exhaustive target and diagnostic enums. The `google-avif` conversion example selects the Android AVIF directory writer.
- `xdremux-compat` exposes `is_heif_mime` for both HEIF and `image/avif`. A HEIC-only route should check its own MIME type.
- Include `channel_configuration` and `program_config` in exhaustive `AacConfiguration` literals. Readers can destructure with `..`. This Rust struct is separate from the C/JNI LLP1 wire contract.

The public consumer tests exercise Android → Apple → Android → Apple. The replay command compiles the external consumer facade, examples, and tests with an explicit local dependency override in a separate harness.

```sh
python3 scripts/consumer_replay.py --xdremux-repository PATH --check-consumer-sources
```

See [verification](VERIFICATION.md) for commands and receipts and [Research notes](research.md) for reference sources.
