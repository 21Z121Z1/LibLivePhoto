# Asset model

[简体中文](ASSET_MODEL.zh-CN.md)

A `MotionAsset` groups resources by declared or observed identity, time, and semantics. It records layout, format, dialect, and provenance separately. Each source is one immutable byte sequence. A resource is a view into one source, with a role and ordered extents. A container describes that resource's physical JPEG, HEIF, or BMFF structure.

## Resources and tracks

`ResourceId(0)` names the primary still and `ResourceId(1)` names the primary motion video. Other IDs identify auxiliary and unknown resources. BMFF tracks belong to a video container. A track ID comes from `tkhd`, while a track index describes its order in the movie. Both are independent of resource IDs.

A child resource may overlap the enclosing parent. Independent top-level extents are disjoint. A zero-length Android directory item can refer to shared data. Extraction follows extent order, including multi-extent HEIF items.

Unknown bytes remain in their own resource or in an enclosing resource. JPEG application metadata and HEIF items are individually extractable. Samsung SEF records retain their wire names, and unclaimed source regions retain headers and padding. Vendor role names remain available when a generic role is unknown.

## Time and validation

`MediaTime` stores a signed integer and a nonzero timescale. Writers use exact integer rescaling. An Apple writer can rescale the movie timeline to represent fractional source ticks while retaining the media timeline and encoded samples. Overflow, unsupported edit rates, and fragmented timeline rewrites return errors.

A track records its media scale, duration, and edit list. The validator checks supported nonfragmented sample tables for counts, arithmetic overflow, and sample ranges inside `mdat`. Tracks with neither sample-size table still expose their header fields. See [Core integration](CORE_INTEGRATION.md).

## Video roles

The model represents primary video, secondary video, substitution video, autoplay, depth, portrait, vendor auxiliary, and unknown video. Android Motion Photo 1.0 assigns the secondary track in its two-video contract to substitution. OPlus stream 2 stays a vendor auxiliary resource with an unresolved role. Samsung `MotionPhoto_AutoPlay` remains `UnknownVideo`. Xiaomi `depthMotionPhoto` remains opaque pending a verified role mapping.

## Parser limits

| Input or structure | Default limit |
| --- | --- |
| Combined source bytes | 256 MiB |
| Recovery scan | 64 MiB tail, 128 candidates |
| XMP | 4 MiB, XML depth 128, 64 directory items |
| Movie layout | 256 tracks, 1,000,000 samples across validated tracks |
| HEIF extents | 4,096 per item, 65,536 per `iloc` |

File readers enforce the input budget before reading or allocating. Recovery requires unambiguous metadata to select among multiple complete videos.

## Glossary

| Term | Meaning |
| --- | --- |
| Extent | Half-open byte interval `[lower_bound, upper_bound)` in one source. |
| Layout, format, dialect | Storage arrangement, standard resource and metadata rules, and vendor or historical interpretation. |
| Provenance | Basis of a fact: declared, observed, recovered, or inferred. |
| Presentation time | Exact media time associated with the still. |
| Pairing identifier | Identity declared in multiple resources. File names serve as labels. |
| Secondary video | A video distinct from the primary. A substitution role requires a rule permitting that video to stand in for the still. |
| Sidecar | File that carries exact resource bytes outside the target's native resource graph. |
| Preservation evidence | A byte, sample, or exact-time comparison for a named property. |
| Compatibility | Acceptance by a named consumer and version, recorded with supporting evidence. |
