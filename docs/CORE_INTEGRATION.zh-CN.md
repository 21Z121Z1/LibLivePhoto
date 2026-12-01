# 核心集成

[English](CORE_INTEGRATION.md)

用 Rust API 检查输入、提取资源或制定转换计划。[资产模型](ASSET_MODEL.zh-CN.md)说明资源 ID、区间和精确时间。支持的输入与写入目标见[格式支持](FORMAT_SUPPORT.zh-CN.md)。

## 输入和输出

| 入口 | 输入 |
| --- | --- |
| `parse(Input, options)` | 借用字节切片。 |
| `open(PathInput, options)` | 从路径读取有大小限制的快照。`PathInput::Parts` 显式关联静图和视频，并接受调用方提供的精确时间。 |
| `open_file(FileInput, options)` | 读取已打开的普通文件的区间，支持单文件、Apple 配对和调用方声明的独立素材。`FileRange { file, offset, length }` 必须非空且位于文件内。 |
| `open_fd(BorrowedFd, offset, length, options)` | Unix 下复制文件描述符，按位置读取。调用方继续持有原描述符和游标。 |

资源区间相对于读入的快照。分配内存前按两份输入的合计大小检查预算。读取期间应保证内容稳定，文件缩小时返回 I/O 错误。Windows 上 `open_file` 在 `seek_read` 后恢复游标，调用方须协调同一文件及克隆句柄的其他操作。其他平台会报告位置读取不受支持。

`extract` 可向任意 Rust `Write` 写入原始资源字节，包括由描述符打开的文件。`plan(...).execute()` 返回 `ComposedAsset` 缓冲区和报告，调用方用它们落盘并按需原子替换。`still_bytes()` 返回静图容器和其中的辅助数据。

`xmp_bytes()` 返回主 XMP 包的原始字节。JPEG 借用 APP1 标识符之后的包，HEIF 和 AVIF 按限额组装项目区间。`None` 表示没有 XMP 包，格式错误或存在歧义时会报错。容器元数据仍可单独提取。

## 转换和样本描述

写入目标须匹配静图编码。`AndroidHeif` 使用 HEIC，`AndroidAvif` 使用 AVIF，二者改写元数据后追加 `mpvd`。Apple 配对接受 JPEG 或 HEIF。需要改变静图编码时，由调用方提供转码后的静图。Android 时间必须能精确换算成整数微秒，各种无法映射资源策略都受此约束。1/3 秒会阻止计划执行。

默认 Android 计划保留视频字节。`ConversionPlan::relabel_video_major_brand` 可就地将内嵌视频的 `ftyp` 主品牌改成 `mp42`。主品牌为 `qt  ` 时保留原值。兼容品牌列表、轨道及样本偏移均保持原样。见 [CLI 参考](CLI.zh-CN.md#生成目标)。

`sample_descriptions()` 和 `inspect_video_sample_descriptions()` 按合计预算读取内嵌或独立 MP4/MOV 的样本描述，报告轨道 ID、样本条目 FourCC 和编码尺寸、`tkhd` 矩阵、原始编解码与 HDR 属性及音频条目的版本和样本大小。扩展超出支持的盒列表布局时返回 `UnsupportedLayout` 和 `sample entry extensions are not a box list`。

AAC 的 AudioSpecificConfig 提供对象类型、采样率和声道数。报告会同时列出这些声明和原始音频样本条目字段。

- AAC-LC 的声道配置为零时，解析器按限额读取 Program Config Element（PCE），由前方、侧方、后方的单声道与双声道元素，以及低频元素计算声道数。数据元素和耦合元素单独记录。保留原始配置、注释字节和元素标签。
- 支持的 PCE 可带显式的无 SBR 同步后缀。遇到核心编码器依赖、GA 扩展、非 LC 或带 SBR 的 PCE，或未知后续语法时，报告不受支持。
- QuickTime `mp4a` 条目版本 0 和 1 可直接包含 `esds`，也可用一个有界的 `wave`，其中 `frma` 须匹配、`esds` 唯一、末尾为空标记，可带全零 `mp4a` 标记。描述符冲突或混用、出现未知子盒或 `esds` 版本时，解析器报告不受支持。该检查的范围限于版本 0 和 1 的容器声明。

用 `plan_with_capabilities` 传入 `MediaCapabilities`，限制宿主接受的编解码和音频参数。例如，可允许 `avc1`、`hvc1`、AAC 对象类型 2、最多双声道与 44.1 或 48 kHz。每个样本描述都须符合要求。已知不兼容会以 `TranscodeRequired` 阻止执行。AAC 声明未知或 `esds` 无法读取时，计划报告存在无法映射的资源。默认 `plan` 保留完整的源影片及 AAC 原始语法，PCE 之外的后续 AAC 语法按原始字节保留。

## 一致性检查

CLI、C 或 JNI 的只读检查接收一个输入。动态照片可先提取原视频，再调用视频配置，也可使用 Rust 方法直接检查。

```sh
llp conformance STILL.avif --options-json '{"profile":"heif-color-2025"}'
llp conformance VIDEO.mp4 --tracks 1,2 --options-json '{"profile":"google-video-container-1.0"}'
```

`validate_google_video_container` 和 `MotionPhoto::google_video_conformance` 检查 Google Motion Photo 1.0 所列的声明、轨道数量、关联和顺序。第一个 ID 指定主轨道，可选的第二个不同 ID 指定次轨道。角色未知或声明不受支持时需要调用方处理。`Violation` 和 `Unsupported` 使 `checked_rules_satisfied()` 和操作的 `success` 返回 `false`，报告仍列出 `Recommendation`。配置检查独立于默认的结构 `check`。Android 宿主可通过应用内 JNI 调用。

次视频逐帧对应属于建议，检查使用支持的编辑之后的有理数 CTS，按精确匹配寻找对应帧。样本尺寸按读到的值报告。AAC 采样率规则使用 48,000 Hz、96,000 Hz 和字面值 44,000 Hz。公开文本写的是 44 kHz，因此 44,100 Hz 报 `Unsupported`。调用方可在自己的能力计划中允许 44,100 Hz。受支持的 LC/PCE 和 `wave` 声明参与检查。

## 显示与色彩元数据

`still_metadata()` 返回原始 EXIF 方向、八种 EXIF 方向的正交变换及单独的 HEIF `irot`、`imir` 声明。坐标 x 向右、y 向下，`imir` 轴 0 交换上下，轴 1 交换左右。变换组合、裁切和任意影片矩阵的处理由调用方决定。方向缺失、EXIF 值为零等未知声明，以及显式的单位变换分别表示。

ICC 作为原始字节保留。CICP 原色、传递函数、矩阵和范围分别返回。传递代码 16 表示声明了 PQ，18 表示声明了 HLG。缺失或未解释的色彩字段保持原状。HEIF 写入保留主属性顺序、未知属性、编解码配置和原始 HDR 元数据。

将提取或重组后的 ICC 字节传给 `inspect_icc_structure`。它借用原始配置和相对于配置字节 0 的标签区间。`validate_icc_structure` 与 `icc-structure-v4.4` 检查 ICC.1:2022 的部分固定头字段、声明长度和标签区间，包括完整共享范围与填充。输入限额为 16 MiB 和 4,096 个标签，其他版本报告 `Unsupported`，私有标签保留原始字节。日期、类别、PCS、必需标签、配置 ID 哈希和 LUT 不在该结构检查的范围内。写入器保留源配置的字节。

HEIF 载荷读取支持自包含的构造方法 0 和 1，遇到方法 2 或外部项目源时拒绝。追加元数据时，旧 `meta` 内绝对定位的项目数据仍然有效，构造方法 1 的区间留在相应 `idat` 内。组装器在复制前检查 4,096 个区间和 16 MiB 被引用字节的上限。

`validate_heif_color_information` 与 `MotionPhoto::heif_color_conformance` 检查 ISO/IEC 23008-12:2025 第 6.5.5 节中的数量、ICC 与 `nclx` 配对，以及对应原色和传递值为 2 的声明。它合并各 `ipma` 中支持的关联，并报告重复关联、未知类型或不支持的布局。调用方可以把检查结果作为输出前提。普通转换保留原声明，并在改写后比较元数据。

HEIF 色彩检查的项目、属性、关联行和问题各限 4,096 个，关联总数限 65,536，被引用的 `colr` 数据限 16 MiB。静图元数据检查的主图属性关联限 4,096 条，其载荷限 16 MiB。重复引用也计入预算。检查出错时，计划在写入前报告。`StillDisplayMetadataEqual` 与 `StillColorMetadataEqual` 记录改写后的实际比较，报告同时保留编码载荷和精确时间检查。

## 厂商元数据和显式选择

`MetadataEngine` 读取普通 JPEG、HEIC、AVIF 的数据块和头部区间、原始元数据以及提供者声明。支持所识别的等价命名空间前缀和不含 `mpvd` 的普通 HEIF XMP。用 `disableThirdParty` 和提供者启用列表控制扫描。对已保存的集合做分类时会清除源验证状态。内存、路径、文件范围、Unix 描述符和 `metadata` 操作使用同一套提供者配置。提取从原文件复制完整块，并检查输出预算。

`inspect_samsung_videos` 列出 SEF 声明的视频记录。显式选择会复制选中视频的原容器。vivo 一致性报告列出静图和视频的声明，并按原样保留含义未知的时间字段。见[厂商格式](FORMAT_SUPPORT.zh-CN.md#厂商扩展)与 [CLI 提取](CLI.zh-CN.md#提取媒体和元数据)。

`inspect_camera_album_footer` 读取在两份独立 vivo 原件中观察到的 CameraAlbum 尾部，返回原始 JSON 和区间、整数声明，以及外层和 JSON 标识符是否一致。解析器检查大小、嵌套深度和重复键。`rawJson` 保留数字的原始写法，包括 `imageTime` 整数。`camera_album` 提供者给出可提取的 `camera-album.footer` 块。`length2=2` 的独立 55 字节变体由静态记录和合成样本覆盖。

`inspect_vivo_media_extensions` 与 `MotionPhoto::vivo_media_extensions` 需要以 `ftyp` 开头的完整连续 BMFF 数据。它们读取顶层 `vivoMediaEStream` 和 `vivoMediaExtInfo` UUID。两份原件各有 31 条流。API 借用载荷字节，返回有序键、不透明编码标签、目录与结构区间及 CameraAlbum 尾部。重复键各自保留。未知标签、尾部时间单位和拍摄配对唯一性保持未解析。

Rust 方法返回相对于影片的区间。`vivo_media` 提供者把 `vivo.stream-payload`、目录与尾部块映射到源快照。路径、描述符和 C/JNI 使用相同的元数据适配层。可选元数据格式异常时会报告诊断，原始尾部仍可提取。每种已知 UUID 最多一个。输入限 256 MiB、顶层盒限 65,536 个、流限 4,096 条，流载荷合计限 16 MiB。元数据集合限 4,096 块、合计 16 MiB。

## 定时元数据

`agtm_at(MediaTime)` 返回原始 AGTM 样本字节、轨道与样本 ID、呈现区间和解码后的版本 0 基础字段。读取器使用已校验的样本表、`ctts` 和显式的 `it35`/T.35 声明。单位速率编辑将空段、裁切和重复段映射到影片时间，并在编辑边界裁剪区间，保留原始样本 ID 与载荷。扫描样本前先选定一个顺序编辑，沿用合计提取预算。缺少样本时返回空向量。编辑与查询时间须精确换算成轨道刻度。遇到分片、其他速率、溢出、不支持的版本、截断字段或无法进行整数换算时返回错误。

`decode_agtm` 读取版本 0 的所有替代图像规则、公共及独立曲线和混合、x/y 坐标、显式或 PCHIP 斜率、角度、切线斜率、模式选择器与自定义色度。固定参考实现忽略六个编码混合系数，Rust 解码器保留其原始整数，并保留未知选择器、完整原始字节和未知尾随位。`reference_json()` 映射首条规则，`details_json()` 给出所有规则。对独立 MP4 或 MOV 用 `extract_agtm_from_video`。

`decode_video_metadata` 和 `extract_video_metadata` 读取已有的 Google 评分与防抖描述符，保留精确时间、原始和未知位及语义问题。九项同输入向量与固定参考解码器比较。`metadata_packets` 按解码顺序在编辑前的轨道时间线上返回原包及合成偏移，包括编辑速率不受支持时的原始数据。`extract_video_metadata` 将载荷内的时间按声明的影片时间处理并与 XMP 核对，直接使用该时间。

调用方明确声明编辑前的视频 CTS 时，使用 `project_scoring_media_times`。分别指定主视频和高分辨率视频轨道，按含 `ctts` 的精确 CTS 匹配源样本，并按单位速率编辑映射样本索引。输出保留原评分位，按影片时间返回所有重复出现，并区分已裁切和未指定的结果。找不到匹配、其他编辑速率、溢出、分片、无法精确换算为整数微秒或超过合计输出预算都会失败。该接口返回已有评分的时间映射。

## 重封装操作

`remux::remove_metadata_tracks(movie, ids)` 接受唯一的元数据轨道 ID。它在追加生效的 `moov` 前后校验轨道，并列出删除和保留的轨道。未引用的样本仍留在 `mdat` 中。分片影片、带段索引的影片、轨道引用和不支持的影片级盒会被拒绝。普通提取和动态照片生成保留 AGTM 等元数据轨道。

`remux::import_tracks`、`remove_tracks`、`optimize`、`optimization_support` 和 `track_summary` 提供通用重封装与查询。改写会升级或重定位块偏移，保留编码样本和精确时间，为导入的轨道分配唯一 ID，并报告元数据侧车及丢弃的字节。仅在显式选择精简时删除未引用媒体。非分片布局使用 `stsc` 和 `stco` 或 `co64`，样本大小表可用 `stsz` 或版本 0 的 `stz2`，后者的位宽为 4、8 或 16。改写保留紧凑的 `stz2` 样本大小，要求 `mdat` 自包含。分片、段索引、外部引用或未知偏移布局会报错。差分测试覆盖 H.264 B 帧、AAC、Apple 元数据和 `hvc1`。见[重封装比较脚本](../scripts/mp4_differential.py)。

## 下游集成

- 穷举匹配输入时处理 `PathInput::Parts`。目标及诊断枚举可扩展，匹配时保留兜底分支。转换示例用 `google-avif` 选择 Android AVIF 目录写入器。
- `xdremux-compat` 的 `is_heif_mime` 同时匹配 HEIF 和 `image/avif`。只处理 HEIC 的调用路径需要用自己的 MIME 条件筛选。
- 写完整的 `AacConfiguration` 结构体字面量时，加上 `channel_configuration` 和 `program_config` 字段。读取时可用 `..` 解构其余字段。该 Rust 结构体与 C/JNI 的 LLP1 传输格式各自定义。

外部调用测试走一遍 Android → Apple → Android → Apple。以下命令在独立测试环境显式覆盖本地依赖，编译下游的接口、示例和测试。

```sh
python3 scripts/consumer_replay.py --xdremux-repository PATH --check-consumer-sources
```

执行命令及记录见[验证](VERIFICATION.zh-CN.md)，参考来源见[研究笔记](research.zh-CN.md)。
