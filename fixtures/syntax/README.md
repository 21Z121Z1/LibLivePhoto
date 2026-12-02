# Syntax fixtures

[简体中文](README.zh-CN.md)

The ICC vectors exercise the 4.4 profile envelope with opaque private tags and a 4.3 version rejection. The MOV uses repository-owned video and encoded silence with a 48 kHz stereo AAC-LC Program Config Element in a QuickTime `wave` wrapper. The `stz2` derivative changes the sample-size index and retains the original packets and timeline.

```sh
python3 scripts/create_syntax_fixtures.py --out NEW_DIRECTORY
```

The [source ledger](https://github.com/21Z121Z1/LibLivePhoto/blob/2fb54887aba91c0fbb607120038b93afc7dca8f0/evidence/syntax-round3-sources.json) records the original commands, hashes, and reference-source licenses. Use FFmpeg `7.1.5-0+deb13u1` with its native AAC encoder and bitexact flags to reproduce the encoded bytes. The fixture data uses the repository license. FFmpeg is a separate GPL-enabled development tool.

## Acceptance cases

[cases.json](cases.json) identifies 42 cases by their input and expected-output SHA-256 hashes. Expectations cover specific fields, classified errors, unsupported layouts, original media, and transport parity.

- The direct AAC sample uses the same video and silence encoded without `-aac_pce`. Malformed variants change the descriptor syntax.
- The compact-index input contains 103 unreferenced bytes in its single `mdat`. Compaction removes those bytes and preserves all 17 packets.
- The AGTM sample comes from the owned bindings fixture. It uses compact sizes and relocated chunk offsets and keeps the original AGTM bytes.

`cargo run --locked --manifest-path tools/xtask/Cargo.toml -- test-syntax-contracts` runs the CLI and checks eight output movies, including the import, removal, and legacy `stsz` outputs, against ffprobe. The independent comparison covers 198 packets, their SHA-256 hashes, exact DTS/PTS/duration, and indexed `mdat` positions.

To regenerate the acceptance inputs and expected outputs, use another new directory. CI uses the checked-in inputs.

```sh
cargo build --locked -p liblivephoto-native
python3 scripts/create_acceptance_fixtures.py --out NEW_ACCEPTANCE_DIRECTORY
```
