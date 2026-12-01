# Architecture

[简体中文](ARCHITECTURE.zh-CN.md)

LibLivePhoto parses immutable inputs into an [asset graph](ASSET_MODEL.md). A conversion plan borrows that graph and returns output buffers, resource dispositions, and preservation checks. The caller chooses how to publish the output, including atomic filesystem operations.

## Crate boundaries

| Crate | Responsibility |
| --- | --- |
| `liblivephoto-format` | Dependency-free bounded readers, errors, FourCCs, JPEG segments, raw EXIF, and BMFF structures. |
| `liblivephoto` | Asset inspection, Android XMP, Apple pairing, extraction, structural validation, conversion, and vendor extensions. OPlus LPEX and Samsung SEF use the shared container readers. |
| `liblivephoto-bridge` | Owned inspection manifests and original media bytes for display adapters. |
| `liblivephoto-interface` | Shared operations for CLI, native, and WASM callers. Encodes LLP1 for bindings. |
| `liblivephoto-native` and `liblivephoto-cli` | The C/JNI boundary and the command-line tool that writes files. |

Keep format readers in the shared crate so adapters and consumers such as XDRemux can reuse them. It owns codec and HDR policy, stabilization, Vision inference, and platform-library integration. The core works on encoded samples and metadata. Supply Apple geometry values explicitly from the host.

## Conversion and publication

Parse from borrowed bytes or bounded file snapshots. The asset keeps immutable source views. A plan with blockers fails execution. Provide corrected input or select another target to build a new plan.

The `pvt` module reads a bounded Apple directory and packages a validated pair using the required member names and XML complement plist. Packaging keeps the existing pair bytes. The caller supplies the output directory. See [format layouts](FORMAT_SUPPORT.md) and [conversion policies](COMPATIBILITY.md#conversion-policy).

## Metadata rewrites

- HEIF writes new metadata payloads and an active `meta` while retaining original coded-item locations.
- JPEG writers adjust MPF-relative offsets when metadata changes segment positions.
- Apple MOV pairing retains media offsets and appends timed metadata and an active `moov`.
- The raw EXIF writer redirects structural pointers while retaining unknown entry bytes. Apple pairing makes the new MakerNote active and reports old EXIF as unmapped. With an explicit sidecar policy, the original EXIF can accompany a minimal active EXIF for JPEGs near the segment limit.

Production adapters use field rules and independent test vectors. The research index links to vendor observations, limits, and open field mappings. [Research notes](research.md)
