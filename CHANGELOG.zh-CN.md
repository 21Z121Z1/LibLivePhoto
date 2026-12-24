# 更新记录

[English](CHANGELOG.md)

## 0.2.0 — 2026-12-24

在下述此前未发布工作的基础上，进行发布收敛与正确性加固：

- 修复 build 与转换中的色彩字段及元数据处理（conformance 失败会阻止转换；移除 Edit List 时保持 sample 时间；严格执行照片时间取整/丢失检查与方向、方言策略）。
- 元数据编辑保留 JPEG MPF 与 Gain Map 载荷，Android 重复保存产物字节保持一致。
- 提升解析器与流式读取器对畸形或截断 JPEG/SEF/box 结构的健壮性，加固 JNI/native/Android 文件描述符生命周期与边界，并修正 Swift bridge `photoTime` 解码。
- 在打包、验证与差分脚本中支持 `CARGO_TARGET_DIR`（含相对路径）。
- 四组发布门禁工作流要求精确 `main` SHA 校验以及 `main` 上无路径过滤的 `push` CI；移除一次性的 `v0.1.0` push 发布工作流，新增本地回环稀疏 registry 发布幂等/恢复测试。

- `llp build --target apple-pvt` 可从实况照片配对或其他受支持输入写出 Apple `.pvt` 目录。`llp parse` 和 `llp check` 可以读取该目录。已有配对保留原字节。新配对使用 `--pair-id` 和现有 Apple 静图/视频写入器。不宣称 Photos 可以导入。

- 增加 OPlus、vivo、小米、荣耀、华为、魅族、中兴及 Apple 的可执行契约。样本任务核对每份公开样本的 SHA-256。
- 兼容模式读取有明确边界的荣耀、华为与魅族 JPEG 尾部或 XMP 格式。增加 ColorOS 与旧版小米相册的 JPEG 识别检查。
- JPEG 元数据编辑保留 GainMap 目录与 MPF 引用。替换可定位的旧视频，并保持 Android 重复保存字节相同。
- 验证 Apple 封面样本并计算精确的编辑后时间。相同参数重复封装保留文件字节。保留描述辅助图像的 HEIF XMP。
- 通过 `experimental-vendors` 启用 OPlus JPEG、vivo 单文件和 vivo 最小双文件写入。

- Android 写出默认采用 `GCamera:`，读取兼容同一 URI 的其他前缀。
- `llp xmp` 支持从 JPEG、HEIF、AVIF、SEF 提取 XMP。
- 增加 `LayoutInvariantReport`、`llp check` 的 `layoutInvariants` 和容器级 `EmbeddedVideoSummary`。
- 增加 `MotionPhoto::demux`、`MotionPhoto::strip_to_still` 及 `llp demux` / `llp strip`，不重编码静图。

- 新增有界 `probe_reader` / `probe_path` 与 `llp probe`，报告文件区间和读取字节数；新增 `MotionPhotoStream` 流式导出及 `parse_movie_info_reader`。
- 支持大于 32 MiB 的单文件流式 CLI 操作和 Android 描述符路径（2 GiB 输入预算），保留旧快照接口与独立元数据预算。

- 默认构建提供 `OplusJpeg`、`VivoJpeg`、`VivoPair`、`XiaomiJpeg` 目标，新增厂商推荐路由、CLI 目标及旧实验模块兼容别名。
- OPlus APP1 XMP 上限为 65502 字节；静图清理只清除 EXIF UserComment 中的 OLive 位，保留其他标志位。

- 小米 JPEG 的已知时间必须精确表示为非负 i32 微秒；未知时间合成为 0，并在报告中标明生成而非精确保留。OPlus 与 vivo 单文件使用各自的 XMP 时间契约，不施加小米 i32 限制。vivo 双文件使用默认帧索引映射，时间量化或未知时间合成均在报告中标明。独立辅助资源按 `Reject`、`PreserveSidecars` 或 `DropExplicitly` 处理。

- 新增一等公民只读 HDR / Gain Map 元数据探测（`HdrGainMapSummary`、`MotionPhoto::hdr_summary`、`inspect_still_hdr_summary`、`parse_jpeg_mpf`），并在 `llp parse`、`llp check`、`llp probe`、`llp demux`、`llp strip` 中输出 `hdrSummary`。
- 校验 JPEG MPF（`0xB000`/`0xB001`/`0xB002`）副图边界、SOI 起始标记及 `Container:Directory` `GainMap` 长度一致性；在 JPEG/HEIF 构建、拆包与剥离链路中逐字节无损保留 `hdrgm:*`、`OpCamera:hdrVersion`、ISO 21496-1 APP2 载荷与 HEIF `tmap` / GainMap `auxC` 项。

## 0.1.0 — 2026-11-06

Rust 核心与 `llp` CLI 的首个普通版本。GitHub Releases 提供源码和 SDK 归档，并记录 crates.io 的发布状态。

- 检查、提取、结构检查和转换受支持的 Apple 实况照片、Android 动态照片及 Samsung SEF 布局，不转码媒体。
- 按明确的转换与无法映射资源策略保留精确资源字节和有理数照片时间，提供有界厂商元数据检查。
- 声明最低 Rust 版本为 1.88。
- 提供英文、简体中文文档和发布说明。
- 随包提供测试和示例所需的合成数据、README 与许可证文本，并在源码仓库之外验证消费程序。
- 提供含依赖声明、源身份与文件哈希的主机 SDK 归档。
- C/JNI、Android AAR、Swift、WASM 和 `xdremux-compat` 保留实验标记。

0.1.0 发布记录汇总了已完成的实机测试。见[兼容性记录](docs/COMPATIBILITY.zh-CN.md#实机验证)。

## 兼容性约定

正式支持的 Rust 核心和 `llp` 在 0.2.x 补丁版本中保持公开源码兼容，以及已有 CLI 选项/JSON 字段含义。不兼容改动使用新的次版本。JSON 消费程序必须接受新增字段和诊断；面向人的消息不是稳定标识符。0.2.x 期间最低 Rust 版本保持 1.88。实验绑定与 `xdremux-compat` 不在此保证内，其不兼容改动会另行说明。
