# 兼容性与转换

[English](COMPATIBILITY.md)

## 实机验证

下方转换表分别列出样本检查和已公开的实机结果。运行报告中的 `consumerAcceptance` 为 `Unverified`。

记录实机结果时，注明源文件和输出的 SHA-256、写入目标和策略、设备、系统、相机与相册版本。分别检查识别、播放、视频选择、封面显示和选择、辅助资源、编辑、保存和导出。对导出的文件复查资源、时间与 HDR。

## 厂商接收条件

| 使用方 | 调用方或写入器使用的规则 |
| --- | --- |
| ColorOS 相册 17024084 | `JpegOLiveReader.b` 检查第一段 Adobe XMP APP1，要求 `MotionPhoto=1`，遇到 `MicroVideoVersion` 时拒绝。可用 `oplus_gallery_jpeg_probe` 检查。 |
| 小米相册 4.3.1.15-global | `XmpHelper.isGoogleMotionPhoto` 要求以微秒表示、非负且能放进有符号 32 位整数的封面时间。可用 `xiaomi_legacy_gallery_jpeg_probe` 检查。标准 Android 读取器使用有符号 64 位时间。 |
| vivo 相册 11.0.6.9 | `z60/n.c` 将选定的静图元数据移入视频 UUID 盒。同一数据流键在两份文件中都存在时，Rust 写入器取视频端条目。 |
| 魅族 SDK | `SaveLivePhoto.setLivePhotoXmpInfo` 声明 8 字节填充，JPEG 复制路径直接追加视频。Android 写入器以实际填充长度为准。 |
| 中兴 SDK | `xme.c.c` 将负时间写成零。标准 Android 读取器和写入器用 `-1` 表示未知时间。 |
| 荣耀、华为、魅族和中兴相册 | 实机接收待验证。转换使用标准 Android JPEG 写入器。 |

源码观察和对应测试见[厂商契约](../evidence/contracts/vendors/)。

用 `VivoPairProfile::from_reference` 读取参考 JPEG 和 MP4，再把配置与调用方选定的帧号传给 `write_vivo_pair`。写入器以参考尾部为默认值，保留源文件的未知字段。将 `stream_box` 设为 `None` 可省略参考数据流盒。报告记录编码样本的比较结果。小米 `depthMotionPhoto`、深度载荷和子视频之间的关系待对应人像样本确认，目前按不透明数据保留。

## 转换策略

将 `TargetProfile` 和 `WritePolicy` 传给 `MotionPhoto::plan`，再对可执行的计划调用 `execute`。目标包括保留源文件、Android JPEG/HEIF/AVIF、Apple 配对和三星 SEF JPEG。`WritePolicy` 控制配对标识符和目标格式无法容纳的资源。

| 无法映射的资源策略 | 结果 |
| --- | --- |
| `Reject`（默认） | 阻止执行 |
| `PreserveSidecars` | 按原字节写入独立的侧车文件，并报告缺失的目标映射 |
| `DropExplicitly` | 记录每项省略的资源 |

报告列出保留、改写、生成、无法映射、丢弃和需要转码的资源。保留记录标明比较的属性，包括完整源字节、视频容器字节、编码载荷、精确照片时间或提取的资源字节。

- Apple 配对需要标识符和已知的精确时间。为每个新配对分配唯一标识符，至少包含 4 个 ASCII 字符，并避开 NUL。实测中 ImageIO 误读了较短的内联大端标识符，因此写入器将 MakerApple Tag 17 的值存放在目录项以外。
- Android XMP 用整数微秒保存已知的照片时间。1/3 秒这类无法精确表示的值会阻止转换，这一规则适用于所有资源处理策略。
- 写入器沿用原编码。静图需要在 JPEG 与 HEIF 之间转换时，计划返回 `TranscodeRequired`，由调用方提供转换后的静图。

## 跨格式执行约定

| 源 | 目标 | 自动化检查 | 实机结果 |
| --- | --- | --- | --- |
| Android JPEG，包括 ColorOS 15/16、小米和 vivo 样本 | Apple 配对 | 原始样本、编码视频、精确时间，无法映射的资源写为侧车 | 未验证 |
| Android HEIF 和三星 HEIF 样本 | Apple 配对 | 原始样本的图像项和编码视频载荷 | 未验证 |
| Apple JPEG 配对 | Android JPEG | Android → Apple → Android → Apple 合成往返，比较 Android 阶段的视频容器字节、媒体载荷和精确时间 | 未验证 |
| Apple HEIF 配对 | Android HEIF | HEIF 写入及时间的精确表示 | 未验证 |
| 照片时间未知的 JPEG | 三星 SEF JPEG | 直接记录写入与 SEF 边界测试 | 未验证 |
| 已解析的动态照片 | 保留源文件 | 比较完整源字节 | 未验证 |
| 已解析的 JPEG 资源 | 实验性 OPlus JPEG | EXIF 标记、XMP、MPF、GainMap 及视频字节 | ColorOS 编辑器播放过此前生成的 SDR 与 UltraHDR 文件。相册网格识别待验证。 |
| 已解析的 JPEG 资源 | 实验性 vivo 单文件或最小配对 | 尾部、数据流盒、Tag 700 及重复保存 | 未验证 |

## Android 输出与 Google 相册扫描

Android 目录将主品牌为 `qt  ` 的视频声明为 `video/quicktime`，MP4 声明为 `video/mp4`。写入器默认保留视频字节。QuickTime 往返和 HEIF 用例会核对 XMP MIME、视频字节与精确时间。见 [Motion Photo 1.0 MIME 表](https://developer.android.com/media/platform/motion-photo-format#item-mime-type-values)。

静态分析 Google 相册 8.0.0.1011730683（versionCode 52642432）时观察到以下路径。

- JPEG 检测读取 Adobe XMP APP1。存在 `MicroVideo=1` 时优先用旧偏移字段，因此 Android 写入器更新 XMP 时移除旧 MicroVideo 字段。
- HEIC 扫描要求静图主品牌为 `heic`，末尾顶层盒为 `mpvd`，并读取 `meta/iinf` 中首个 `application/rdf+xml` 类型的 `mime` 条目。Rust 写入器通过 `cdsc` 引用找到主图的 XMP，将对应的 `infe` 放在最前，保留项 ID 和其他 XMP 项的 `iref` 引用。新建 XMP 项在 ID 能放进 16 位时使用 `infe` 版本 2，否则用版本 3。
- 该 HEIC 视频定位器接受主品牌 `mp42` 和 `qt  `。`relabel_video_major_brand` 和 CLI 的 `--relabel-video-brand mp42` 就地修改视频 `ftyp` 主品牌，保留静图品牌（包括 `mif1`）、兼容品牌列表、PCM 及辅助轨道。
- 已追踪的本地扫描和播放路径缺少 AVIF 动态照片分支。`google-avif` 按 Motion Photo 1.0 写入 XMP 和 `mpvd`。

`plan` 检查容器、资源和时间。采样条目扩展超出支持的盒布局时报告布局不受支持。需要进一步约束采样条目、AAC 对象类型、声道数和采样率时，用 `plan_with_capabilities` 传入调用方的要求。AAC 配置未知会阻止这个计划。见[核心集成](CORE_INTEGRATION.zh-CN.md)。

## 转换示例

运行 `cargo run -p liblivephoto --example convert -- PROFILE NEW_OUTPUT_DIR STILL [MOVIE] [--pair-id ID] [--sidecars|--allow-drop]`。支持 `preserve`、`google-jpeg`、`google-heif`、`google-avif`、`apple` 和 `samsung-jpeg-sef`。

示例会打印计划，用库的读取器校验输出，并逐个写入新目录。侧车文件名包含资源 ID，`report.txt` 记录资源的处理结果。用 `llp build --target apple-pvt` 可将 Apple 配对和版本 1 的补充 plist 打成一个目录。见 [CLI 生成目标](CLI.zh-CN.md#生成目标)。

Android 写入器默认使用 `GCamera:`，读取兼容同一 URI 的其他前缀。`llp check` 的 `layoutInvariants` 报告视频 EOF 对齐、尾随字节、GainMap/MPF 顺序和新旧字段混写；厂商源文件不必满足写出约定。

流式入口 `probe_reader`、`extract_video_to`、`demux_to`、`strip_to_still_to` 和 `parse_movie_info_reader` 具有独立文件与元数据预算。Android `probe` 使用描述符；超过 32 MiB 的受支持单文件导出可走 2 GiB 描述符路径，小文件仍保留原有快照提取语义。客户端 160 MiB 响应预算不变。设备相册兼容性不由流式测试证明。

默认构建新增 OPlus、vivo 单文件/双文件、小米 JPEG 目标。`TargetProfile::recommended_for_manufacturer` 提供静态推荐；厂商目标的编码媒体和容器契约需要独立校验，不能据此推定实机相册接受。
