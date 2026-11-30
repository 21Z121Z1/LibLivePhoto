# Compatibility and conversion

Read, write, validation and target-consumer status are separate fields.
Runtime reports use `Unverified` for target consumers. A successful parser or
writer does not establish Camera, Gallery, Photos, editing or device acceptance.

`TargetProfile` selects source preservation, Android JPEG, Android HEIF, Apple
pairing, or the limited Samsung JPEG SEF contract. `WritePolicy` selects pairing
identity and the treatment of unmapped resources. No writer transcodes media.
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
Android conversion defaults to an exact integer microsecond timestamp when time is
known. An explicit bounded quantization policy can authorize rounding. No writer
silently rounds time. The Samsung SEF writer currently requires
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
| Apple HEIF pair | Android HEIF | HEIF writer; exact default or explicitly bounded microsecond quantization | Unverified |
| Parsed JPEG with no known presentation time | Samsung JPEG SEF | Bounded SEF direct-record writer and contract tests | Unverified |
| Any implemented reader | Original source | Complete source byte comparisons | Does not establish cross-vendor recognition |
| Explicit JPEG/movie parts + matching vivo reference profile | Experimental vivo dual pair | Synthetic footer/payload tests. The reader accepts the 31-byte Gallery suffix. The profile writer can copy reference stream metadata. | Unverified |
| JPEG still and MP4 or QuickTime movie | Experimental OPlus JPEG | Synthetic marker-order, MPF and repeat-write tests. L3-Fixture comparisons of encoded media | L4-Device. Prior SDR and Ultra HDR files played in the ColorOS editor. Revised output and album import are UNKNOWN |
| JPEG still and movie or vivo JPEG Motion Photo | Experimental vivo single-file JPEG | Synthetic stream and Tag 700 tests. L3-Fixture repeat-write comparisons | L2-Gallery. 11.0.6.9 has a JPEG consumer path. Generated-file import is UNKNOWN |
| Xiaomi Ultra HDR JPEG through experimental OPlus JPEG | Experimental vivo single-file JPEG | L3-Fixture. GainMap bytes, MPF ranges, exact cover time and encoded movie comparisons. Repeat-write comparison | UNKNOWN |
| JPEG still and movie | Standard Android JPEG for Xiaomi, Honor, Meizu and ZTE | Strict round-trip tests. L3-Fixture Xiaomi GainMap, movie and cover-time comparisons | Xiaomi has L2-Gallery paths for 4.3.1.15 and 5.4.3.12. Honor, Meizu and ZTE are UNKNOWN |
| Bounded Honor or Huawei `LIVE_` trailer | Standard Android JPEG or source copy | Synthetic exact extraction and sidecar tests. Source copy retains the trailer | UNKNOWN |

An Apple time such as 1/3 second cannot be expressed exactly in Android integer
microseconds. The default Android plan blocks it even when sidecars or explicit drops
are allowed. `TimePolicy::NearestMicrosecond { max_error_nanoseconds: 334 }` permits
333333 microseconds and reports the exact signed error, -1000/3 nanoseconds.
A 333 ns limit still blocks it. Reports use `PresentationQuantized`, not
`ExactPresentationEqual`, for that change. A still-container change blocks until
the caller supplies transcoded input. No codec or HDR conversion runs here.

The older Xiaomi Gallery probe `XmpHelper.isGoogleMotionPhoto` reads a
nonnegative signed 32-bit microsecond timestamp. Supply a known timestamp in
this range when this probe is necessary. The Android writer can also encode
an unknown timestamp. The other Xiaomi paths have separate static checks.

A standard JPEG replacement uses the declared directory and the measured still
boundary. It removes a complete old movie at that boundary. It retains the
still-owned GainMap and updates MPF references. A private Honor or Huawei
trailer can remain in source copy output or in a sidecar. The trailer frame
number and playback fields have no verified mapping to an exact timestamp.

The `experimental-vendors` feature enables OPlus and vivo profile writers.
ColorOS album recognition depends on a separate system path. Gallery import is
UNKNOWN for both vivo writer profiles and for Honor, Huawei, Meizu and ZTE.
See the versioned evidence in [Format support](FORMAT_SUPPORT.md).

The Android directory declares the supported movie container's MIME type from its
`ftyp` major brand. A `qt  ` movie uses `video/quicktime`; the MP4 profile uses
`video/mp4`. JPEG and HEIF writers retain the movie bytes. Synthetic QuickTime
round trips and an HEIF-still fixture contract check the actual XMP value, movie
bytes and exact time. A successful BMFF parse alone does not prove codec or
Gallery compatibility. The permitted types are defined by the official
[Motion Photo 1.0 MIME table](https://developer.android.com/media/platform/motion-photo-format#item-mime-type-values).
`android_capabilities()` reports track count, AVC/HEVC/AV1 sample-entry/configuration
headers, dimensions, and supported AAC-LC descriptor/channel/sample-rate fields.
Conflicts and unsupported encodings remain `Unknown`; known violations are
`Unsupported`. Two-video frame correspondence, complete codec configuration semantics
and decoded media are not certified. Audio sample-entry versions beyond 0/1 and
96 kHz configurations that cannot be reconciled with their fixed-point header remain
unknown. See the [QuickTime sample-rate field](https://developer.apple.com/documentation/quicktime-file-format/sound_sample_description_version_1/sample_rate).

`MediaPolicy::ReportOnly` preserves existing behavior. `RejectUnsupported` blocks
known violations; `RequireKnownCompatible` also blocks unknown header capabilities.
Neither policy establishes full specification conformance or Google Photos acceptance.
The independent ffprobe/ffmpeg harness checks generated media and the cached public
corpus. Its decoded frame/audio evidence remains distinct from Gallery evidence.

`cargo run -p liblivephoto --example convert -- PROFILE NEW_OUTPUT_DIR STILL
[MOVIE] [--pair-id ID] [--sidecars|--allow-drop]` is a complete standalone consumer.
Profiles are `preserve`, `google-jpeg`, `google-heif`, `apple` and
`samsung-jpeg-sef`. The example prints the plan before execution, validates output
through the library's reader, and publishes only into a new directory. It rejects
unmapped resources by default. Sidecars are separate files with resource IDs;
`report.txt` describes their disposition. A new Apple pair requires a caller-owned
unique pairing identifier. The example is not an atomic production publisher.

Device acceptance must record the source and output SHA-256, target profile and
policy, device, OS, Camera and Gallery versions. Record recognition, playback,
cover display, cover selection, edit, save and export independently, then repeat
resource/time/HDR checks on exported files. Until such a run exists, each field
remains unverified. CI provides structural and independent decoder evidence.
The [consumer-case workflow](evidence/CONSUMER_CASES.md) records actual device runs;
record creation or completeness checking does not promote a writer's support state.
