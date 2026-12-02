# 提取前检查完整响应大小

[English](bounded-extraction.md)

共享接口在复制选中资源的有效载荷前计算整份响应的大小。`CheckedExtraction` 借用资源选择，向核心提取器传入 `io::sink()` 得到各项的精确字节数。核心核对资源归属，并按声明顺序读取各区间。CLI 通过 `process` 取得结果时也执行检查，可以直接使用结果而无需序列化 LLP1。

提取计划和 `OperationResult::into_envelope` 共用 `checked_response_len`。计入序列化后的 success/metadata 包装、每份响应固定的 12 字节、每个文件固定的 20 字节、UTF-8 名称和 MIME，以及全部有效载荷。字段长度须能用 `u32` 表示，资源 ID 须能用 `i64` 表示。

| 限制 | 上限 |
| --- | --- |
| 共享接口输入 | 128 MiB |
| 请求 | 1 MiB |
| 响应 JSON | 64 MiB |
| 完整 LLP1 响应 | 320 MiB，含边界 |
| 输出文件数 | 4,096 |
| 重组后的 HEIF XMP | 4 MiB |

不同 SharedData ID 可以指向同一区间。每个选中 ID 的数据均全量计入，重复 ID 无效。输出保留选择顺序、资源 ID、名称、MIME 和有效载荷。默认提取共用这项限额检查，存在 XMP 时计入重组后的数据。响应超限时返回 `invalidRequest`，消息为 `response budget exceeded`。

## 重跑响应检查

```sh
cargo run --locked --manifest-path tools/xtask/Cargo.toml -- verify-extraction run --evidence evidence/local/verify-extraction
```

重放在临时克隆中调用 `process` 和核心提取器，降低响应上限，统计已完成复制的资源字节数。上限设为 8,192 字节时，基线 `b1c556314b0939a6370f68fcd8be63089f7b3883` 复制了 46,768 字节后返回成功。修复后，超限请求在计数仍为 0 时返回错误，覆盖有效载荷本身超限和计入封包开销后超限两种情况。

一份精确为 4,919 字节的 LLP1 响应在上限为 4,919 时通过，为 4,918 时失败。显式选择、默认提取和 XMP 不可用的结果均与基线逐字节比较。接口测试另行覆盖任意资源顺序、JPEG 和 HEIF 默认提取、靠后的无效 ID，以及由两个有序区间组成的 7 字节项。

## 重放已有的累计限额检查

四项测试覆盖三次变更。脚本在每项测试前核对生产代码的 Git blob。

| 修复提交 | 检查的限额 |
| --- | --- |
| `82abd717963f8c6e78ddce3babf22f49427c8048` | 评分样本、复制的载荷和描述符总数。 |
| `0651b8020a6f4a41a353e9937932b902f1687966` | 重叠 AGTM 记录的样本、载荷和曲线限额。 |
| `71818fbc4d724dea4e326ac642142a5d60e4fd57` | 所有视频轨道共用的帧清单限额。 |

基线须执行指定测试，在断言处失败并返回 101。修复后须返回 0。E3 使用 `cd2159d375d22498c9437b7df87c2546700a9288` 的测试依赖，直至修复后的运行才替换原有生产代码前缀。回执保存提交、命令、源码哈希和日志哈希。见[验证说明](VERIFICATION.zh-CN.md)和[验证流程指南](../.agents/skills/verify-liblivephoto/SKILL.md)。
