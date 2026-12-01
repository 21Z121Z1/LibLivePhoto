# 更新记录

[English](CHANGELOG.md)

## 未发布

- `llp build --target apple-pvt` 可从实况照片配对或其他受支持输入写出 Apple `.pvt` 目录。`llp parse` 和 `llp check` 可以读取该目录。已有配对保留原字节。新配对使用 `--pair-id` 和现有 Apple 静图/视频写入器。不宣称 Photos 可以导入。

- 增加 OPlus、vivo、小米、荣耀、华为、魅族、中兴及 Apple 的可执行契约。样本任务核对每份公开样本的 SHA-256。
- 兼容模式读取有明确边界的荣耀、华为与魅族 JPEG 尾部或 XMP 格式。增加 ColorOS 与旧版小米相册的 JPEG 识别检查。
- JPEG 元数据编辑保留 GainMap 目录与 MPF 引用。替换可定位的旧视频，并保持 Android 重复保存字节相同。
- 验证 Apple 封面样本并计算精确的编辑后时间。相同参数重复封装保留文件字节。保留描述辅助图像的 HEIF XMP。
- 通过 `experimental-vendors` 启用 OPlus JPEG、vivo 单文件和 vivo 最小双文件写入。

- Android 动态照片与纯静图写出默认改用 `GCamera:` 前缀。读取端按命名空间 URI 解析，`Camera:`、`GCamera:` 与自定义文档前缀仍可解析；测试覆盖三种写法。
- `llp xmp` 支持从 JPEG、HEIF、AVIF、SEF 容器提取并解析 XMP 数据包，同时继续接受纯 XMP 文档输入。
- 增加 `LayoutInvariantReport` 与 `llp check` 的 `layoutInvariants` 对象：视频 EOF 对齐、未声明尾随字节、GainMap 与 MPF 顺序、Motion Photo 与旧版 MicroVideo 混写。
- 增加 `MotionPhoto::demux` 与 `MotionPhoto::strip_to_still`，以及 `llp demux` / `llp strip`，在不重编码静图的前提下输出纯净静图与内嵌视频。
- 增加纯容器级 `EmbeddedVideoSummary`（时长、编码/显示尺寸、旋转、视频/音频编码、品牌、`moov` 顺序、大小），接入 `llp parse` 与 `llp check`；阈值策略仍由宿主 App 决定。

- 新增有界 `Read + Seek` 探测（`llp probe`、协议 `{"action":"probe"}`）：报告格式、方言、区间与实际读取字节数，不把整文件快照进内存。新增流式 `extract_video_to`、`demux_to`、`strip_to_still_to` 导出与 `parse_movie_info_reader`。
- Android 解耦文件大小与元数据内存预算：2 GiB 流式描述符路径服务 `probe`、`extract`、`demux`、`strip`；旧字节快照路径保留服务 32 MiB 与 JNI 128 MiB 上限，XMP/moov/box/XML 预算独立。
- 将 OPlus JPEG、vivo 单文件 JPEG、vivo 最小双文件配对与 Xiaomi JPEG 写入器转正合入默认构建的 `TargetProfile`（`OplusJpeg`、`VivoJpeg`、`VivoPair`、`XiaomiJpeg`），通过 `llp build --target oplus-jpeg|vivo-jpeg|vivo-pair|xiaomi-jpeg` 与 `TargetProfile::recommended_for_manufacturer` 暴露；补充 OPlus APP1 XMP 65502 字节上限校验，在 `strip_to_still` 中清除 OPlus `EXIF UserComment` 实况位（`0x800000`），并保留 `experimental-vendors` 作为兼容别名。

## 0.1.0 — 2026-11-06

Rust 核心和 `llp` CLI 的首个普通版本。GitHub SDK/源码发布与 crates.io 上传分别记录可用状态。

- 检查、提取、结构检查和转换受支持的 Apple 实况照片、Android 动态照片及 Samsung SEF 布局，不转码媒体。
- 按明确的转换与无法映射资源策略保留精确资源字节和有理数照片时间，提供有界厂商元数据检查。
- 声明最低 Rust 版本为 1.88。
- 提供英文、简体中文文档和发布说明。
- 随包提供测试和示例所需的合成数据、README 与许可证文本，并在源码仓库之外验证消费程序。
- 提供含依赖声明、源身份与文件哈希的主机 SDK 归档。
- C/JNI、Android AAR、Swift、WASM 和 `xdremux-compat` 保留实验标记。

维护者已确认完成实机验证，公开记录尚未逐项列出设备、系统和操作组合，见[兼容性记录](COMPATIBILITY.zh-CN.md#实机验证)。自动化构建收据只描述自身覆盖范围。

## 兼容性约定

正式支持的 Rust 核心和 `llp` 在 0.1.x 补丁版本中保持公开源码兼容，以及已有 CLI 选项/JSON 字段含义。不兼容改动使用新的次版本。JSON 消费程序必须接受新增字段和诊断；面向人的消息不是稳定标识符。0.1.x 期间最低 Rust 版本保持 1.88。实验绑定与 `xdremux-compat` 不在此保证内，其不兼容改动会另行说明。
