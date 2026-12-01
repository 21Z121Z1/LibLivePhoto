# 研究笔记

[English](research.md)

支持的布局见[格式支持](FORMAT_SUPPORT.zh-CN.md)，实机和 CI 覆盖见[兼容性](COMPATIBILITY.zh-CN.md)。[厂商契约](../evidence/contracts/vendors/)记录字节级要求、样本来源和从厂商组件中观察到的行为。[契约 schema](../evidence/contracts/schema.json)定义记录字段，[样本清单](../fixtures/manifest.json)用哈希标识原件。

## 参考实现比对

- [Google 差分脚本](../scripts/google_differential.py)用固定版本的 Google 参考代码与 LibLivePhoto 处理同一输入。[Google 覆盖笔记](https://github.com/21Z121Z1/LibLivePhoto/blob/2fb54887aba91c0fbb607120038b93afc7dca8f0/evidence/GOOGLE_CORE_COVERAGE.md)列出比对的操作。
- [MP4 差分脚本](../scripts/mp4_differential.py)比较样本和容器处理结果。[重封装记录](https://github.com/21Z121Z1/LibLivePhoto/blob/2fb54887aba91c0fbb607120038b93afc7dca8f0/evidence/mp4-remux-d5729c7.json)标明比对的版本和结果。
- [语法样本](../fixtures/syntax/README.zh-CN.md)说明如何重建自有的 ICC、AAC、紧凑索引和定时元数据输入。语法测试用独立解封装器比对包哈希、精确时间和字节偏移。

## 已记录的观察

- [厂商与平台笔记](https://github.com/21Z121Z1/LibLivePhoto/blob/2fb54887aba91c0fbb607120038b93afc7dca8f0/evidence/VENDORS.md)按格式组织研究资料。[厂商拍摄样本清单](https://github.com/21Z121Z1/LibLivePhoto/blob/2fb54887aba91c0fbb607120038b93afc7dca8f0/evidence/VENDOR_RESEARCH_20261019.md)记录素材来源和观察到的布局。
- [三星 SEF 笔记](https://github.com/21Z121Z1/LibLivePhoto/blob/2fb54887aba91c0fbb607120038b93afc7dca8f0/evidence/SAMSUNG_SEF_SPEC.md)说明尾部与目录语法。[组件观察记录](https://github.com/21Z121Z1/LibLivePhoto/blob/2fb54887aba91c0fbb607120038b93afc7dca8f0/evidence/SAMSUNG_APK_ROUND7.md)标明软件包版本和静态选择规则。
- [标准检查记录](https://github.com/21Z121Z1/LibLivePhoto/blob/2fb54887aba91c0fbb607120038b93afc7dca8f0/evidence/NORMATIVE_CONFORMANCE.md)列出依据的版本和所实现的检查。调用方式见[核心集成](CORE_INTEGRATION.zh-CN.md#一致性检查)。
- [跨平台检查](https://github.com/21Z121Z1/LibLivePhoto/blob/2fb54887aba91c0fbb607120038b93afc7dca8f0/evidence/stable-baseline-4848e5f.json)和[移动端与 SDK 检查](https://github.com/21Z121Z1/LibLivePhoto/blob/2fb54887aba91c0fbb607120038b93afc7dca8f0/evidence/mobile-and-sdk-d5729c7.json)记录检出提交、作业和报告。

[提交 `2fb5488` 中的证据目录](https://github.com/21Z121Z1/LibLivePhoto/tree/2fb54887aba91c0fbb607120038b93afc7dca8f0/evidence)保留完整的历史笔记、来源清单和回执。按[验证说明](VERIFICATION.zh-CN.md)生成当前检出的回执。
