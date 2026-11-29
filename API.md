# API and JSON contracts

The supported minimum Rust version is 1.96. The default crate forbids unsafe code
and has no platform or codec dependency. Generate reference documentation with
`cargo doc --workspace --no-deps`.

## Parsing and resources

`Input::SingleFile`, `Input::ApplePair` and `Input::Parts` borrow their bytes.
`MotionPhoto::open` owns a full input snapshot within the shared byte budget
(256 MiB by default). Filename similarity is not pairing evidence.

`MotionPhoto::parse_resources(still, movie, time, auxiliary, options)` accepts
`AssociatedResource` values with an explicit role, MIME type, vendor role and optional
relationship. These resources receive independent source entries and stable IDs
within the returned asset. The parser validates bounds and relationship targets.
It does not infer depth, portrait or autoplay semantics from names.

## Conversion policies

```rust
use liblivephoto::*;

fn bounded_android(photo: &MotionPhoto<'_>) -> std::result::Result<ComposedAsset, MotionPhotoReadError> {
    let options = ConversionOptions {
        write: WritePolicy {
            unmapped: UnmappedPolicy::PreserveSidecars,
            ..WritePolicy::default()
        },
        time: TimePolicy::NearestMicrosecond { max_error_nanoseconds: 334 },
        media: MediaPolicy::RejectUnsupported,
    };
    photo.plan_with_options(TargetProfile::AndroidJpeg, options).execute()
}
```

`plan(target, WritePolicy)` remains an exact-time, report-only media wrapper.
`CompatibilityReport.blocker_details` has stable `BlockerCode` values and optional
resource IDs. The original string `blockers` remains for existing callers.
`TimeAdjustment` records original time, written time and a signed rational error.
The source model stays immutable. Quantization uses nearest microsecond with
nonnegative ties upward. The caller must supply an error bound.

`execute_to` accepts a sink factory `FnMut(&OutputFileInfo) -> io::Result<W>`.
The plan prepares and validates all outputs before calling the factory. It borrows
movie bytes for Android output and unchanged source/sidecar extents. It buffers
rewritten still metadata and Apple/SEF remuxed containers. A write failure can leave
a partial sink; atomic publication and cleanup belong to the caller.

## Resource bundles

`ResourceBundle::capture(&photo, Some(&conversion))` creates a version 1 manifest
and named files. `None` captures only original sources. The manifest contains the
source association, resource graph, exact time, roles/relationships, SHA-256 values,
optional output files and conversion report. `manifest_json()` and `files()` expose
the bytes without filesystem side effects.

`ResourceBundle::load` accepts a bounded loader callback. It rejects unsupported
versions, unsafe or duplicate file names, size/hash mismatches and resource graphs
that differ from reparsing the original sources. The callback must honor its byte
limit before allocation. `bundle.parse(options)` re-imports the original graph.
Restoration uses original source bytes. Converted outputs alone cannot reconstruct
arbitrary vendor metadata. Hashes detect byte changes; they do not authenticate who
created a manifest or prove that a consumer used an auxiliary resource.

## Range I/O

`RangeReader<R: Read + Seek>` exposes bounded `read_range` and `copy_range` methods.
`MotionPhotoIndex::read` retains bounded XMP/HEIF metadata and seeks over movie
payloads. JPEG entropy is scanned with a fixed buffer. Its default limits are
16 GiB input, 16 MiB metadata and 65,536 box/marker entries.

The index reports `validation_scope = "directory_and_container_headers"`.
It does not replace full resource/track validation, detect private secondary-video
topology or establish decoder correctness. The caller must keep the indexed source
unchanged while extracting; equal file lengths are not content identity evidence.

## JSON version 1

Public reports use `schema_version: 1`. Enum values use snake case. Time ticks,
byte offsets/lengths, track durations and edit-list signed times are decimal strings.
Timescales, IDs and bounded counts are numbers. Consumers must preserve integer
strings; converting through a floating point number can lose precision.

`MotionPhotoReadError::code()` provides a stable category. `to_json()` wraps it as
`{"schema_version":1,"error":{"code":"…","message":"…"}}`.
The CLI adds a `preflight` object when conversion blockers prevent execution.
Human messages are descriptive and must not be used as error identifiers.

The Python adapter preserves this JSON structure and exposes `LibLivePhotoError.code`
and `.report`. It executes the CLI with separate argv entries and a timeout.
It is a process boundary, not a native Python extension or a Swift/Kotlin ABI.
