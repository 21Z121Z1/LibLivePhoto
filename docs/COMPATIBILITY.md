# Compatibility and conversion

[简体中文](COMPATIBILITY.zh-CN.md)

## Device verification

The conversion table lists published device results alongside fixture checks. Runtime reports use `Unverified` for `consumerAcceptance`.

For a device run, record the source and output SHA-256, write target and policy, device, OS, and Camera and Gallery versions. Check recognition, playback, video selection, cover display and selection, auxiliary use, edit, save, and export separately. Recheck resources, time, and HDR on the exported files.

## Vendor admission rules

| Consumer | Rule used by the caller or writer |
| --- | --- |
| ColorOS Gallery 17024084 | `JpegOLiveReader.b` checks the first Adobe XMP APP1 packet. It requires `MotionPhoto=1` and rejects `MicroVideoVersion`. Use `oplus_gallery_jpeg_probe` for this check. |
| Xiaomi Gallery 4.3.1.15-global | `XmpHelper.isGoogleMotionPhoto` requires a nonnegative signed 32-bit cover time in microseconds. Use `xiaomi_legacy_gallery_jpeg_probe`. The standard Android reader uses signed 64-bit time. |
| vivo Gallery 11.0.6.9 | `z60/n.c` transfers selected still metadata into movie UUID boxes. The Rust writer takes the movie entry when a stream key occurs in both files. |
| Meizu SDK | `SaveLivePhoto.setLivePhotoXmpInfo` declares eight padding bytes. The JPEG copy path appends the movie directly. The Android writer uses the actual padding. |
| ZTE SDK | `xme.c.c` writes zero for a negative requested time. The standard Android reader and writer use `-1` for unknown time. |
| Honor, Huawei, Meizu, and ZTE Gallery | Device acceptance is unverified. Conversion uses the standard Android JPEG writer. |

Source observations and tests are recorded in the [vendor contracts](../evidence/contracts/vendors/).

For a vivo reference pair, use `VivoPairProfile::from_reference` with a JPEG and MP4, then pass the profile and the caller's frame index to `write_vivo_pair`. The writer uses the reference footers as defaults and keeps source values for unknown fields. Set `stream_box` to `None` to omit the reference stream box. The output report records the encoded sample comparison. Xiaomi `depthMotionPhoto`, depth payloads, and subvideo associations remain opaque pending matching portrait samples.

## Conversion policy

Use `MotionPhoto::plan` with a `TargetProfile` and `WritePolicy`, then call `execute` on an executable plan. The targets preserve the source or write Android JPEG/HEIF/AVIF, an Apple pair, or Samsung SEF JPEG. `WritePolicy` controls pairing identity and resources the target cannot represent.

| Unmapped resource policy | Result |
| --- | --- |
| `Reject` (default) | Block the plan |
| `PreserveSidecars` | Write exact resource bytes to separate files and report the missing target mapping |
| `DropExplicitly` | Record each omitted resource |

The report records preserved, rewritten, generated, unmapped, dropped, and transcode-required resources. Evidence identifies the property compared: full source bytes, video container bytes, encoded payloads, exact presentation time, or extracted resource bytes.

- Apple pairing needs an identifier and a known exact time. Assign each new pair a unique identifier of at least four ASCII characters, excluding NUL. The writer stores MakerApple Tag 17 out of line because ImageIO misread shorter inline big-endian identifiers in the recorded probes.
- Android XMP stores known presentation time in integer microseconds. A time such as 1/3 second blocks the plan under every unmapped-resource policy.
- Writers use the original encoding. Switching still containers between JPEG and HEIF reports `TranscodeRequired` until the caller supplies the converted still.

## Cross-format execution contracts

| Source | Target | Automated checks | Device result |
| --- | --- | --- | --- |
| Android JPEG, including ColorOS 15/16, Xiaomi, and vivo fixtures | Apple pair | Original fixtures, encoded movie and exact time, sidecars for unmapped resources | Unverified |
| Android HEIF and Samsung HEIF fixtures | Apple pair | Original fixture image items and encoded movie payloads | Unverified |
| Apple JPEG pair | Android JPEG | Synthetic Android → Apple → Android → Apple round trip, including video container bytes on the Android leg, media payloads, and exact time | Unverified |
| Apple HEIF pair | Android HEIF | HEIF writer and exactly representable time | Unverified |
| JPEG with unknown photo time | Samsung JPEG SEF | Bounded direct-record writer and SEF tests | Unverified |
| Any parsed motion photo | Preserve source | Full source byte comparisons | Unverified |
| Parsed JPEG resources | Experimental OPlus JPEG | EXIF tag flags, XMP, MPF, GainMap, and video bytes | ColorOS editor playback for prior SDR and UltraHDR output. Album grid recognition is unverified. |
| Parsed JPEG resources | Experimental vivo single file or minimal pair | Footer, stream box, Tag 700, and repeated saves | Unverified |

## Android output and Google Photos scanner

The Android directory declares `video/quicktime` for a `qt  ` major brand and `video/mp4` for the MP4 profile. Writers preserve video bytes by default. The QuickTime round trips and HEIF tests compare the XMP MIME value, movie bytes, and exact time. See the [Motion Photo 1.0 MIME table](https://developer.android.com/media/platform/motion-photo-format#item-mime-type-values).

Static analysis of Google Photos 8.0.0.1011730683 (versionCode 52642432) found these paths:

- JPEG detection reads the Adobe XMP APP1 packet and prefers the legacy offset when `MicroVideo=1` is present. The Android writers remove legacy MicroVideo fields when rewriting XMP.
- The HEIC scanner requires still major brand `heic` and a final top-level `mpvd`. It reads the first `application/rdf+xml` `mime` entry in `meta/iinf`. The Rust writer resolves the primary image's XMP using `cdsc` references and places its `infe` first, keeping item IDs and the other XMP items' `iref` links. A new XMP item uses `infe` version 2 when its ID fits in 16 bits, and version 3 otherwise.
- That HEIC video locator accepts `mp42` and `qt  ` major brands. `relabel_video_major_brand` and CLI `--relabel-video-brand mp42` edit the video `ftyp` major brand while keeping the still brand (including `mif1`), the compatible-brand list, PCM, and auxiliary tracks.
- The traced local scanner and player paths lack an AVIF Motion Photo branch. `google-avif` writes the Motion Photo 1.0 XMP and `mpvd` layout.

`plan` checks container, resource, and time structure. A sample-entry extension outside the supported box layout reports an unsupported layout. Use `plan_with_capabilities` to also enforce caller-declared sample entries, AAC object type, channel count, and sample rate. Unknown AAC configuration blocks that plan. See [Core integration](CORE_INTEGRATION.md).

## Try a conversion

Run `cargo run -p liblivephoto --example convert -- PROFILE NEW_OUTPUT_DIR STILL [MOVIE] [--pair-id ID] [--sidecars|--allow-drop]`. Profiles are `preserve`, `google-jpeg`, `google-heif`, `google-avif`, `apple`, and `samsung-jpeg-sef`.

The example prints the plan, validates output with the library reader, and writes files individually into a new directory. Sidecar names include resource IDs, and `report.txt` records dispositions. To package an Apple pair with the version-1 complement plist, use `llp build --target apple-pvt`. See [CLI build targets](CLI.md#build-targets).

Android writers default to `GCamera:` and readers accept other prefixes bound to the same URI. `llp check` reports video EOF alignment, trailing bytes, GainMap/MPF ordering and mixed generations in `layoutInvariants`. Vendor source files need not satisfy output invariants.

Streaming entry points `probe_reader`, `extract_video_to`, `demux_to`, `strip_to_still_to` and `parse_movie_info_reader` have independent file and metadata budgets. Android `probe` uses descriptors; supported single-file exports above 32 MiB can use the 2 GiB descriptor path, while smaller files retain snapshot extraction semantics. The 160 MiB client response budget is unchanged. Streaming tests do not establish device Gallery compatibility.

Default builds include OPlus, vivo single-file/paired and Xiaomi JPEG targets. `TargetProfile::recommended_for_manufacturer` provides static routing; encoded media and container contracts require separate verification and do not establish device Gallery acceptance.
