# LibLivePhoto 命令行

[English](CLI.md)

运行 `cargo build --release -p liblivephoto-cli` 构建 `llp`，或在源码目录用 `cargo install --path crates/liblivephoto-cli --locked` 安装。命令选项见 `llp --help`。

```sh
llp version
llp parse motion.jpg
llp check motion.jpg
llp metadata ordinary.heic
llp extract motion.jpg --still --video --xmp --out new-extracted
llp probe motion.jpg
llp xmp motion.jpg
llp demux motion.jpg --out new-demuxed
llp strip motion.jpg --out new-still
```

## 输入和选项

- `--movie PATH` 提供第二个文件。`parse` 对两个文件校验 Apple 配对，包括标识符是否一致。用 `--parts` 关联独立的静图和视频。两个文件交给 `build` 时默认按独立素材处理，`apple-pvt` 目标默认按 Apple 配对处理。
- 旧快照路径将输入读入内存，两份文件合计最多 128 MiB。用 `-` 读取标准输入，用 `--range OFFSET:LENGTH` 或 `--movie-range OFFSET:LENGTH` 限定文件读取区间。报告中的资源区间相对于读入的字节，`inputRanges` 另列文件偏移和长度。
- `--time VALUE/SCALE` 使用有符号 64 位整数和非零的无符号 32 位时间刻度。要求整数微秒的目标必须能精确表示输入时间，例如 1/3 秒会阻止生成 Android 动态照片。
- `--strict` 启用严格解析。`--disable-3p` 禁用第三方处理器。可重复使用 `--enable-provider NAME`，只启用指定的第三方处理器。
- `--options-json JSON` 设置共享请求字段，同名字段以 CLI 参数为准。`action` 由子命令决定。传入共享接口的请求 JSON 上限为 1 MiB。

## 报告和文件

| 退出码 | 含义 |
| --- | --- |
| `0` | 操作成功，`check` 同时要求 `valid: true` |
| `1` | 库操作、构建计划或检查失败，详情在标准输出的 JSON 中 |
| `2` | 参数、I/O 或文件输出出错，详情在标准错误的 `cliError` JSON 中 |

操作将 `success`、`metadata`、`files` 和 `inputRanges` 写入标准输出。文件条目包含名称、MIME、字节数和资源 ID。字节数和区间以十进制字符串表示。

输出文件需要 `--out NEW_DIRECTORY`。CLI 独占创建目录和各文件，主结果与侧车文件写在同一目录，最后写入 `report.json`。写入出错时会清理本次创建的文件，并尝试删除空目录。错误报告会列出清理失败的路径。进程中断可能留下部分文件，请在退出码为 0 后读取结果。

## 生成目标

```sh
llp build still.jpg --movie video.mp4 --time 13/16 --target google-jpeg --out new-built
llp build still.jpg --movie video.mp4 --time 13/16 --target oplus-jpeg --out new-oplus
llp build still.jpg --movie video.mp4 --time 13/16 --target vivo-jpeg --out new-vivo
llp build still.jpg --movie video.mp4 --time 13/16 --target vivo-pair --pair-id motionphoto00010001000000000 --out new-vivo-pair
llp build still.jpg --movie video.mp4 --time 13/16 --target xiaomi-jpeg --out new-xiaomi
llp build still.heic --movie video.mp4 --time 13/16 --target google-heif --relabel-video-brand mp42 --out new-heic
llp build IMG_0010.HEIC --movie IMG_0010.MOV --target apple-pvt --out IMG_0010.pvt
llp parse IMG_0010.pvt
llp build motion.jpg --pair-id 11111111-2222-4333-8444-555555555555 --target apple-pvt --out motion.pvt
llp build motion.jpg --target google-jpeg --out new-built-single
```

- `google-jpeg`、`google-heif`、`google-avif` 分别生成 `assetMP.jpg`、`assetMP.heic`、`assetMP.avif`，后缀遵循 Motion Photo 1.0 命名建议。`--relabel-video-brand mp42` 可在这三个目标中就地修改内嵌视频的 `ftyp` 主品牌，保留 `qt  `、兼容品牌列表及全部轨道。
- `apple` 生成静图与 MOV 配对。`apple-pvt` 创建以 `.pvt` 结尾的新目录，包含 `{stem}.heic` 或 `{stem}.jpg`、`{stem}.mov` 和 `metadata.plist`。plist 的 `PFVideoComplementMetadataVersionKey` 为字符串 `"1"`。`parse` 和 `check` 把整个包作为一个输入读取。
- 已配对的 Apple 文件按原字节复制，保留 MakerNote 标识符、`com.apple.quicktime.content.identifier` 和 still-image-time。输入是动态照片或用 `--parts` 关联的素材时，传入 `--pair-id ID`，将同一标识符写入静图和视频。选择与静图原编码相符的目标。
- `preserve` 复制源文件，`samsung-jpeg-sef` 写入直接记录式 SEF JPEG。详见[格式支持](FORMAT_SUPPORT.zh-CN.md)。
- 默认计划会拒绝无法映射的资源。用 `--sidecars` 单独保存，或用 `--allow-drop` 记录后省略。生成 `.pvt` 时可用 `--allow-drop` 明确省略，需保留侧车文件时改用 `apple`。`.pvt` 的报告写到标准输出。
- 不带 `--movie` 的单个动态照片或 `.pvt` 输入使用默认 `inputKind`（`"single"`）直接构建；普通静图与视频分开传入时请用 `--parts` 显式关联或传入 `--movie`。
- 非 dry-run 构建完成后，`metadata.resourceReport` 和 `report.json` 按每个资源一条记录给出最终处置状态（`Dropped`、侧车 `Preserved`、`Rewritten` 或 `Preserved`）。`strip` 与 `build` 保留 JPEG 静图的已声明及 MPF 引用的辅助项，仅当 `Item:Padding` 间隙的末尾字节恰好是对应长度的全零填充时才保留该间隙；间隙中的非零字节（如嵌入的 SEF 记录或第二路视频）会被剔除并将 `Item:Padding` 置为 `0`。

- `--dry-run` 返回转换计划，包括阻断原因和资源处理结果，生成媒体文件之前即可查看。

## 提取媒体和元数据

```sh
llp extract input.jpg --options-json '{"samsungRecordIndex":"0"}' --out new-selected
llp agtm motion.jpg --time 13/16 --out new-agtm
llp agtm movie.mp4 --video-input --time 13/16 --out new-agtm-from-video
```

- `extract` 默认提取静图、视频和 XMP。用 `--still`、`--video`、`--xmp` 缩小范围，或用 `--resources IDS` 按逗号分隔的资源 ID 顺序提取。缺少的可选 XMP 会列在 `unavailable` 中。
- `samsungRecordIndex` 按从零开始的 SEF 目录索引提取一个原始视频，索引使用非负十进制字符串。该选项只接受单文件输入和原视频输出，与 `--parts`、`--resources`、静图/XMP 输出、`--time` 和 `--strict` 互斥。须启用三星处理器。默认 SEF 解析和提取要求主视频记录唯一。见[记录选择样本](../fixtures/vendor-selection/)。
- `metadata` 查看源数据块。`extract-metadata --blocks IDS` 按逗号分隔的索引复制完整数据块。`classify-metadata` 对序列化集合进行分类，并返回 `verifiedMotion: false`。请求结构与 [Java/JNI 等绑定](NATIVE_SDK.zh-CN.md) 共用。
- `agtm` 以源文件的照片时间或显式 `--time` 提取二进制样本元数据。指定 `--video-input` 时必须同时给出 `--time`。

## 轨道操作

```sh
llp track-summary movie.mp4
llp optimize movie.mp4 --out new-optimized
llp import-tracks destination.mp4 --movie source.mp4 --tracks 1 --out new-imported
llp remove-tracks movie.mp4 --tracks 3 --out new-removed
```

重封装处理支持的自包含、非分片 MP4/MOV 布局，包括样本大小字段为 4、8 或 16 位的 `stz2` 索引。顶层 `sidx`、外部媒体引用和未知的偏移布局会报错。报告列出轨道映射、保留或丢弃的媒体与填充字节，以及源元数据侧车文件。用 `--compact` 显式丢弃未引用的媒体字节。

## 一致性检查

```sh
llp conformance still.avif --options-json '{"profile":"heif-color-2025"}'
llp conformance movie.mp4 --tracks 1,2 --options-json '{"profile":"google-video-container-1.0"}'
llp conformance profile.icc --options-json '{"profile":"icc-structure-v4.4"}'
```

`conformance` 对单个输入执行只读检查。视频的 `--tracks` 依次指定主轨道和可选的另一条轨道。报告列出 `checkedRules`，以及类型为 `Violation`、`Unsupported` 或 `Recommendation` 的问题。违反规则或遇到不支持的必要条件都会使查询失败。

`icc-structure-v4.4` 接收原始 ICC 字节，检查 4.4 外层结构，报告不支持的版本，并以原始数据保留未知和私有载荷。解析和视频配置检查可读取 AAC-LC/PCE 声道声明及支持的 QuickTime 条目版本 0/1 `wave`/`esds` 结构。配置规则及公开文本中 AAC 的 44 kHz/44100 Hz 表述见[核心集成](CORE_INTEGRATION.zh-CN.md)。

`xmp` 支持原始 XMP 和 JPEG、HEIF、AVIF、SEF 容器。`demux` / `strip` 清理动态照片元数据与视频，不重编码静图，保留 GainMap、EXIF、ICC 并重映射 MPF。`parse` / `check` 提供容器级 `videoSummary`，`check` 还提供 `layoutInvariants`；阈值由宿主决定。

`llp probe` 使用 `Read + Seek`，报告识别结果、格式、方言、区间、文件大小及 `bytesRead`。受支持的本地单文件 `parse`、`check`、`extract`、`demux`、`strip` 在超过 32 MiB 时走流式路径，标记 `streamed: true`；视频按 64 KiB 块复制。流式报告与原快照报告不完全相同，且不支持任意资源 ID 选择。

厂商目标 `oplus-jpeg`、`vivo-jpeg`、`vivo-pair` 与 `xiaomi-jpeg` 需要 JPEG 静图；`vivo-pair` 需要 `--pair-id`。小米目标采用非负 i32 微秒时间戳。设备相册接受情况仍为 `Unverified`。

小米 JPEG 的已知时间必须精确表示为非负 i32 微秒；未知时间合成为 0，并在报告中标明生成而非精确保留。OPlus 与 vivo 单文件使用各自的 XMP 时间契约，不施加小米 i32 限制。vivo 双文件使用默认帧索引映射，时间量化或未知时间合成均在报告中标明。独立辅助资源按 `Reject`、`PreserveSidecars` 或 `DropExplicitly` 处理。
