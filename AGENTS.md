# LibLivePhoto change checks

For resource-extraction work, use the canonical [verification skill](.agents/skills/verify-liblivephoto/SKILL.md). Keep checks proportional for unrelated edits.

| Rule | Enforcement |
| --- | --- |
| Check the complete selected response before copying its payloads. Count distinct IDs separately even when their extents are shared. | Private `CheckedExtraction`, shared `checked_response_len`, and the scaled public-path replay. |
| Keep unknown bytes, request order, default XMP behavior, and explicit invalid-selection errors. | Interface extraction and protocol tests. |
| Preserve the three historical aggregate-budget fixes. A compile failure is not a reproduced behavior failure. | The driver runs the current regression tests. `verify-extraction replay-history` also requires four real historical assertion failures followed by four passes. |
| Run the same extraction verification locally and in CI. | `cargo run --locked --manifest-path tools/xtask/Cargo.toml -- verify-extraction run --evidence evidence/local/verify-extraction` in the extraction verification job. |
| A refused verification launch must preserve an existing session's receipt and scratch files. | `verify-extraction test-ownership` checks `launch` and `run` refusal, including a claim just before directory creation. |

Keep device, decoder, memory, and performance claims limited to evidence actually collected. The extraction driver does not establish those claims.
