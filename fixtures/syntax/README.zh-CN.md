# 语法样本

[English](README.md)

ICC 样本用不透明的私有标签检查 4.4 版配置封装，并覆盖拒绝 4.3 版的情况。MOV 使用仓库自有视频和编码后的静音，在 QuickTime `wave` 中放入 48 kHz 双声道 AAC-LC Program Config Element。`stz2` 派生样本修改样本大小索引，保留原始数据包与时间线。

```sh
python3 scripts/create_syntax_fixtures.py --out NEW_DIRECTORY
```

[来源清单](https://github.com/21Z121Z1/LibLivePhoto/blob/2fb54887aba91c0fbb607120038b93afc7dca8f0/evidence/syntax-round3-sources.json)记录原始命令、哈希和参考资料许可。要逐字节重建编码结果，使用 FFmpeg `7.1.5-0+deb13u1` 的原生 AAC 编码器和 bitexact 参数。样本数据采用仓库许可，FFmpeg 是独立的 GPL 开发工具。

## 验收用例

[cases.json](cases.json)记录 42 个用例的输入和预期输出 SHA-256。预期结果覆盖具体字段、分类错误、不支持的布局、原始媒体及传输字节一致性。

- 直接封装的 AAC 样本使用同一视频和静音，编码时省略 `-aac_pce`。异常样本只改动描述符语法。
- 紧凑索引输入的单个 `mdat` 中含 103 字节未被引用的数据。压实移除这些字节，保留全部 17 个包。
- AGTM 样本取自仓库的绑定用例，使用紧凑大小表和重定位后的块偏移，保留原始 AGTM 字节。

`cargo run --locked --manifest-path tools/xtask/Cargo.toml -- test-syntax-contracts` 运行 CLI，并用 ffprobe 检查 8 个输出影片，包括导入、删除和旧式 `stsz` 的结果。独立比对覆盖 198 个包及其 SHA-256、精确 DTS、PTS、时长和 `mdat` 内索引位置。

重建验收输入和预期输出时另选一个新目录。CI 使用已提交的输入。

```sh
cargo build --locked -p liblivephoto-native
python3 scripts/create_acceptance_fixtures.py --out NEW_ACCEPTANCE_DIRECTORY
```
