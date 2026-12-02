# Complete response checks before resource copies

[简体中文](bounded-extraction.zh-CN.md)

The shared interface sizes the entire extraction response before copying selected resource payloads. `CheckedExtraction` borrows the selection and calls the core extractor with `io::sink()` to obtain each exact byte count. The core validates resource membership and walks extents in declared order. CLI calls through `process` use this check even when they consume the result without encoding LLP1.

`checked_response_len` serves both the extraction plan and `OperationResult::into_envelope`. It counts the serialized success/metadata wrapper, 12 fixed bytes per response, 20 fixed bytes per file, UTF-8 names and MIME values, and all payloads. Each field length must fit `u32`, and each resource ID must fit `i64`.

| Limit | Maximum |
| --- | --- |
| Shared input | 128 MiB |
| Request | 1 MiB |
| Response JSON | 64 MiB |
| Complete LLP1 response | 320 MiB inclusive |
| Output files | 4,096 |
| Reassembled HEIF XMP | 4 MiB |

Distinct SharedData IDs may refer to the same extent. Each selected ID counts in full, and repeated IDs are invalid. The materializer keeps selection order, resource IDs, names, MIME, and payloads. Default extraction uses the same budget check, including the assembled XMP when present. An oversized extraction returns `invalidRequest` with `response budget exceeded`.

## Reproduce the response check

```sh
cargo run --locked --manifest-path tools/xtask/Cargo.toml -- verify-extraction run --evidence evidence/local/verify-extraction
```

The replay runs `process` and core extraction in scratch clones with a reduced response cap and a counter of completed resource writes. At an 8,192-byte cap, baseline `b1c556314b0939a6370f68fcd8be63089f7b3883` returned success after copying 46,768 payload bytes. The corrected path rejects over-budget requests with zero counted bytes, including payload-only and wire-overhead cases.

An accepted response with an exact LLP1 length of 4,919 bytes succeeds at 4,919 and fails at 4,918. Selected output, default extraction, and unavailable-XMP results compare byte for byte with baseline results. Separate interface tests cover arbitrary resource order, JPEG and HEIF defaults, invalid later IDs, and a seven-byte item with two ordered extents.

## Replay earlier aggregate limits

Four tests exercise three changes. The driver verifies the production Git blobs before each test.

| Fix | Budget checked |
| --- | --- |
| `82abd717963f8c6e78ddce3babf22f49427c8048` | Aggregate scoring samples, copied payloads, and descriptor count. |
| `0651b8020a6f4a41a353e9937932b902f1687966` | Sample, payload, and curve limits for overlapping AGTM records. |
| `71818fbc4d724dea4e326ac642142a5d60e4fd57` | One frame-manifest budget across all video tracks. |

The red run must execute the selected test and fail at its assertion with exit 101. The green run must exit 0. E3 takes its test dependency from `cd2159d375d22498c9437b7df87c2546700a9288` and retains the original production prefix until the green run. The receipt retains revisions, commands, source hashes, and log hashes. See [Verification](VERIFICATION.md) and the [verification workflow guide](../.agents/skills/verify-liblivephoto/SKILL.md).
