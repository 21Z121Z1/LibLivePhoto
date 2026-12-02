# 格式支持

[English](FORMAT_SUPPORT.md)

下表列出可处理的文件布局、写入目标和自动化检查。实机结果见[兼容性](COMPATIBILITY.zh-CN.md#实机验证)。

## 动态照片布局

| 布局 | 读取与提取 | 写入 | 自动化检查 |
| --- | --- | --- | --- |
| Android Motion Photo 1.0 JPEG | XMP 目录与追加的视频 | `google-jpeg` | 原始样本、往返、精确时间、媒体字节与异常目录 |
| Android HEIF `mpvd` | XMP 目录与视频盒 | `google-heif` | 原始样本、编码图像项、时间与异常区间 |
| Android AVIF `mpvd` | 使用相同目录和视频盒，静图为 AVIF | `google-avif` | 合成用例、生成样本的参考解析与 FFmpeg 静图解码 |
| Apple JPEG/HEIF + MOV | 匹配静图与视频的标识符，读取 still-image-time | `apple` | iPhone 15 原始配对与生成样本，检查配对、编码媒体与定时元数据 |
| Apple `.pvt` 目录 | 一张 JPEG/HEIC 静图、一个 MOV 和版本 1 的 XML plist | `apple-pvt` 保留已有配对的字节 | 包成员、plist 和配对检查 |
| 旧版 Google MicroVideo | 通过 XMP 的 `MicroVideoOffset` 定位追加的视频 | 转为 Android 动态照片或复制原文件 | 合成目录、偏移与区间用例 |
| 三星 SEF 106/107 | 直接记录和指针记录，包括无版本 HEIF 样本 | `samsung-jpeg-sef` 写入 JPEG 直接记录 | 原始记录、目录边界、异常指针与显式视频选择 |

Android JPEG 在 XMP 中写入 `GCamera:MotionPhoto=1`、`GCamera:MotionPhotoVersion=1` 和 `Container:Directory`。HEIF、AVIF 追加更新后的元数据和顶层 `mpvd` 视频盒，编码图像项留在原处。原 `meta` 盒改为同样大小的 `free` 盒。`Primary` 的填充长度为 `mpvd` 的头部长度，即 8 或 16 字节。见 [Google Motion Photo 测试](../crates/liblivephoto/tests/google_motion_photo.rs)。

Apple 读取 `mebx` 的 still-image-time 标记，并用支持的单位速率媒体编辑和空编辑换算时间。影片没有编辑列表时返回媒体时间。`.pvt` 封装经过校验的配对文件，其中 `PFVideoComplementMetadataVersionKey` 为字符串 `"1"`。

三星的 `SEFH` 目录可位于文件尾部或 HEIF 的 `sefd` 盒中，以 `SEFT` 结尾。`MotionPhoto_Data` 记录可直接内嵌视频，也可通过 `mpv2`、`mpv3` 或 `mpvd` 定位。默认解析要求主视频声明唯一，其他已校验的视频可按 SEF 记录索引提取。JPEG 写入要求照片时间未知，并按显式策略处理无法映射的资源。照片时间已知时可用 Android 目标或复制原文件。见 [CLI 提取示例](CLI.zh-CN.md#提取媒体和元数据)。

## 厂商扩展

标准写入器使用 `TargetProfile`。OPlus JPEG 写入器及下表中的 vivo 配对和写入 API 通过 Cargo 特性 `experimental-vendors` 启用。各字节字段的来源和对应测试见[厂商契约](../evidence/contracts/vendors/)。

| 布局 | 读取与提取 | 写入 | 自动化检查 |
| --- | --- | --- | --- |
| OPlus ColorOS 15/16 JPEG | JPEG 识别及原始单流、双流文件 | 复制原文件、转为 Android 或写入 OPlus JPEG | LPEX、APP 顺序、MPF 引用、GainMap 与 XMP。第二条流作为不透明数据保留。 |
| OPlus OpCamera XMP 与 JXRS | 普通、短、校验和与 JSON 目录布局。HEIC 声明与视频区间各自处理。 | 复制原文件，或按明确的资源映射策略写入标准目标 | 独立于 LPEX 样本的合成与参考测试。保留校验和字节，语义未知。 |
| 小米 Android 风格 JPEG | Android 目录、旧式封面时间和 GainMap | 标准 Android JPEG | 相册识别规则和原始 JPEG 样本 |
| vivo Android JPEG 与 JPEG/HEIF + MP4 配对 | JPEG XMP、配对标识符及尾部和 UUID 区间。配对解析使用 Rust API。 | Android 目标，或 vivo 单文件 JPEG、JPEG/MP4 最小配对和参考配对 | JPEG 样本、元数据迁移、XMP 和 EXIF Tag 700 |
| `CameraAlbum55` 尾部 | 结构、原始 JSON、声明与限额 | 只读取元数据 | 合成输入和异常声明 |
| vivo `vivoMediaEStream` / `vivoMediaExtInfo` UUID | 处理以 `ftyp` 开头的连续数据。两份独立原件各含 31 条不透明流。 | 保留原影片字节或使用 vivo UUID 写入器 | 有序载荷、目录和结构区间、重复键、异常大小与预算 |
| 小米与 vivo 人像、深度数据 | 流角色和关联未知，保留原始字节 | 复制原文件或显式写入侧车 | 字节比较 |
| 荣耀 JPEG `LIVE_` 与反向 TLV | JPEG 尾部、长度和视频区间 | 复制原文件，或转为 Android JPEG 并按需写入侧车 | 20、40、60 字节尾部及剪辑元数据清理 |
| 华为 JPEG `LIVE_` | 共用 40 字节回退尾部。CameraKit 私有布局未知。 | 复制原文件，或转为 Android JPEG 并按需写入侧车 | 回退尾部长度和视频边界 |
| 魅族旧式 JPEG 与 Android 目录 | SDK 字段、封面选择及视频区间 | 标准 Android JPEG | 合成输入与旧 XMP 清理 |
| 中兴 Android 目录 | SDK 容器字段 | 标准 Android JPEG | 合成视频 MIME、精确时间、重复保存字节比较 |
| HarmonyOS MovingPhoto | 调用方对接平台 API | 调用方使用平台 API | 公开 API 研究 |

## 解析和重封装限制

- 严格模式要求标准布局或显式 Apple 配对。Android 目录不可用时，兼容模式可使用合法的 SEF 目录。取证模式报告恢复依据，缺失的时间保持未知。
- Rust 解析器在内存中处理输入字节。处理更大的输入时可提高 `ParseOptions::max_input_bytes`。轨道重封装处理支持的自包含、非分片布局。见 [CLI 轨道操作](CLI.zh-CN.md#轨道操作)。
- 语法用例涵盖 ICC 4.4 外层结构、AAC-LC PCE 声道声明、条目版本 0/1 的 `wave`/`esds`，以及位宽为 4、8、16 的非分片 `stz2` 索引。测试检查字节保留、精确时间和异常输入。见[语法样本](../fixtures/syntax/README.zh-CN.md)。

仓库提供合成测试样本及外部原件的哈希。特定版本的 Google 相册扫描规则见[兼容性](COMPATIBILITY.zh-CN.md#android-输出与-google-相册扫描)。

标准 Android 写入器使用 `GCamera:` 前缀，纯静图使用 `GCamera:MotionPhoto="0"`；读取按命名空间 URI 解析，兼容其他前缀。

有界流式探测与导出支持相应 JPEG、HEIF/AVIF 和厂商布局；`parse_movie_info_reader` 读取视频容器结构而不加载 `mdat`。文件大小预算独立于 XMP、`moov`、`meta` 等元数据预算，静图改写仍可能需要有界缓冲。

`TargetProfile` 新增 `OplusJpeg`、`VivoJpeg`、`VivoPair`、`XiaomiJpeg`，默认构建可用。`experimental-vendors` 保留兼容，旧实验模块仍为别名。OPlus 写出拒绝超过 65502 字节的 APP1 XMP；JPEG 静图清理会清除 OLive 位（`0x800000`），保留其他标志位。

小米 JPEG 的已知时间必须精确表示为非负 i32 微秒；未知时间合成为 0，并在报告中标明生成而非精确保留。OPlus 与 vivo 单文件使用各自的 XMP 时间契约，不施加小米 i32 限制。vivo 双文件使用默认帧索引映射，时间量化或未知时间合成均在报告中标明。独立辅助资源按 `Reject`、`PreserveSidecars` 或 `DropExplicitly` 处理。

只读 HDR 与 Gain Map 探测（`HdrGainMapSummary`，在 `llp parse`、`llp check`、`llp probe`、`llp demux`、`llp strip` 中以 `hdrSummary` 输出）支持解析 JPEG APP2 `MPF\0` 多图条目与完整性校验、XMP `hdrgm:*` / `HDRGainMap:*` / `OpCamera:hdrVersion` 字段、JPEG APP2 ISO 21496-1（`urn:iso:std:iso:ts:21496:-1` / `urn:iso:std:iso:21496:-1`）载荷，以及 HEIF `tmap` 派生项和 GainMap `auxC` 项（`urn:com:apple:photo:2020:aux:hdrgainmap`、`urn:com:red:photo:2020:aux:hdrgainmap`）。构建、拆包与剥离路径逐字节无损透传上述载荷，不做像素渲染或色调映射。
