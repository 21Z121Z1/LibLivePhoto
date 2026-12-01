# 格式支持

[English](FORMAT_SUPPORT.md)

状态对应下列约定，厂商名称本身不证明设备支持。维护者已完成实机验证，表格仍只描述自动化证据。完成情况与逐格式公开覆盖的区别见[设备记录](COMPATIBILITY.zh-CN.md#实机验证)。

| 约定 | 读取 | 写入 | 结构验证 | 原始使用方 |
| --- | --- | --- | --- | --- |
| Android 1.0 JPEG 目录 | 真实样本 | 往返、媒体与时间比较 | 测试及格式错误用例 | 未验证 |
| Android HEIF `mpvd` | 真实样本 | 只追加元数据；项目和时间比较 | 测试及格式错误用例 | 未验证 |
| Android AVIF `mpvd` | 合成约定及一份生成 AVIF/参考比较 | 只追加元数据；编码项目、视频及时间不变 | 参考重新解析与独立静图解码 | 未验证 |
| Apple JPEG/HEIF + MOV 配对 | 原始 iPhone15 配对与生成样本 | 配对元数据、精确时间线、媒体比较 | 配对及已支持定时元数据 | 未验证 |
| Apple `.pvt` 目录 | 一张静图、一个 MOV，以及版本 1 的 XML plist | 封装已验证的 JPEG/HEIC 配对；已有配对保留原字节 | 成员、plist 与配对检查 | 未验证；结构有效不等于 Photos 导入 |
| 旧 Google MicroVideo | 合成约定测试 | Android 转换及源复制 | 边界与目录检查 | 未验证 |
| OPlus ColorOS 15/16 JPEG | L2-Gallery JPEG 识别与 L3-Fixture 单流、双流样本 | 源复制、Android 转换或实验 OPlus JPEG | LPEX、APP 顺序、MPF 引用、GainMap 与 XMP | L4-Device 实机编辑器可播放 SDR 与 UltraHDR 输出 |
| Oplus OpCamera/JXRS 提供者布局 | 合成同输入参考用例；区分 HEIC 声明和视频 | 源复制，或在明确无法映射资源策略下写标准目标 | 普通/短/校验和/JSON 目录结构及类型字段；保留校验和字节但不宣称验证其语义 | 未验证；原始 LPEX 样本不能证明这些变体 |
| Samsung SEF106/107 | 原始直接及指针记录，含无版本 HEIF | 时间未知的 JPEG 直接 SEF；明确无法映射策略 | 目录及无效输入测试 | 未验证 |
| 小米 Android 风格实况照片 | L2-Gallery 识别与 L3-Fixture JPEG 样本 | 标准 Android JPEG | 标准目录、旧版时间范围和 GainMap | 设备接收 UNKNOWN |
| vivo Android JPEG 与双文件配对 | L2-Gallery 元数据路径与 L3-Fixture JPEG 样本 | Android 或实验 vivo 单文件、最小双文件及参考样本写入 | 配对 ID、尾部及 UUID 区间、元数据迁移与 EXIF Tag 700 | 设备接收 UNKNOWN |
| CameraAlbum55 尾部 | 只有合成/静态约定 | 无原生写入器 | 精确结构、限额、原 JSON 和无效声明 | 未验证；无原设备样本 |
| vivoMediaEStream / vivoMediaExtInfo UUID | 两份独立原件，各 31 个不透明流；ftyp 在首的连续快照，有界有序提取及尾部结构 | 保留原影片字节或启用实验 vivo UUID 写入 | 流/目录/结构区间、大小、重复键报告及错误/预算检查 | 未验证；键/tag 不代表已解码流角色或原生相册证据 |
| 小米与 vivo 人像、深度 | 流角色与关联 UNKNOWN | 源保留或明确侧车 | 字节保留测试 | 设备接收 UNKNOWN |
| HarmonyOS MovingPhoto | 已研究平台 API | 调用方负责平台集成 | 不宣称私有磁盘格式约定 | 未验证 |
| 荣耀 JPEG `LIVE_` 与反向 TLV | L1-SDK JPEG 尾部约定，20、40、60 字节合成用例 | 源复制或标准 Android JPEG 与侧车 | 尾部长度、视频区间及剪辑字段清理 | 相册接收 UNKNOWN |
| 华为 JPEG `LIVE_` | 共用 L1-SDK 40 字节回退，CameraKit 布局 UNKNOWN | 源复制或标准 Android JPEG 与侧车 | 尾部长度及视频区间 | 相册接收 UNKNOWN |
| 魅族旧式 JPEG 与 Android 目录 | L1-SDK 字段及视频边界，合成用例 | 标准 Android JPEG | 旧式封面时间选择、视频边界与旧 XMP 清理 | 相册接收 UNKNOWN |
| 中兴 Android 目录 | L1-SDK 容器字段，合成用例 | 标准 Android JPEG | 视频 MIME、精确时间及重复保存字节相同 | 相册接收 UNKNOWN |

Google 相册播放不是本表的一行。写入器按 Motion Photo 1.0 的容器规则处理 JPEG、HEIC 和 AVIF。对一份相册 APK 的静态阅读显示更窄的 HEIC 定位器，且没有追到 AVIF 动态路径。见[兼容性](COMPATIBILITY.zh-CN.md)。

样本不能覆盖全部固件、模式、编解码器或元数据编码。严格模式要求满足已实现标准约定，或明确的 Apple 配对；兼容模式可在 Android 目录不可用时使用有效 SEF 目录；取证模式报告恢复来源，不捏造时间戳。

L2-Framework 观察。Apple 读取器从 `mebx` 样本取得媒体时间，并应用已验证的空编辑和单位速率媒体编辑。没有编辑列表时返回样本的媒体时间。其他定时元数据布局及分片影片重封装仍有限制。大文件需提高输入预算，未实现流式随机访问解析。

Google 的 Oplus JXRS 校验和/JSON 目录用例及纯 OpCamera XMP 有独立于原始 ColorOS LPEX 样本的有界合成/参考覆盖。校验和语义与原生相册兼容性仍未确定。OPlus 第二条流的角色为 UNKNOWN。见[源码/测试映射](https://github.com/21Z121Z1/LibLivePhoto/blob/archive/evidence-20261030/evidence/SOURCE_TEST_MAP.md)和[五厂商证据矩阵](https://github.com/21Z121Z1/LibLivePhoto/blob/archive/evidence-20261030/evidence/VENDOR_RESEARCH_20261019.md)。

[厂商契约](evidence/contracts/vendors/)记录各字节规则的证据及测试。`TargetProfile::OplusJpeg`、`VivoJpeg`、`VivoPair` 与 `XiaomiJpeg` 现已在默认构建中随标准目标一并提供，并新增 `TargetProfile::recommended_for_manufacturer` 推荐路由辅助函数；`experimental-vendors` 保留作为兼容特性别名。`strip_to_still` 同时会清除 OPlus `EXIF UserComment` 的实况标志位（`0x800000`）并保留其余 HDR/ProXDR 标志位。

Android JPEG、HEIF 与 AVIF 写入器使用 `GCamera:` 前缀发布 Google camera 命名空间；纯静图 XMP 使用 `GCamera:MotionPhoto="0"`。读取端按 URI 解析 camera 命名空间，因此 `Camera:`、`GCamera:` 与自定义文档前缀仍可读取。`llp check` 对单文件 Android 目标报告 `layoutInvariants` 对象：视频 EOF 对齐、未声明尾随字节、GainMap 与 MPF 顺序、Motion Photo 与旧版 MicroVideo 混写。

大文件可使用有界流式路径。`llp probe` 与 `probe_reader` 只读头尾区域并报告实际读取字节预算；流式 `extract_video_to`、`demux_to`、`strip_to_still_to` 以固定 64 KiB 块拷贝视频。流式文件预算与元数据内存预算解耦：XMP 上限 4 MiB，`moov`/`meta` 读取各有上限，任何路径都不会把完整视频或 `mdat` 读入内存。

仓库包含合成测试向量及外部原件哈希，不再分发外部照片或专有组件。

第 3 轮加入可选 ICC4.4 外层检查、AAC-LC PCE 声道声明和 entry-version0/1 wave/esds 检查，以及非分片索引替代 `stz2` 的 4/8/16 位形式。这些是有边界的语法/保留约定，不是完整 ICC/AAC 语义、色彩/音频渲染或原生相册支持。见[范围及执行](https://github.com/21Z121Z1/LibLivePhoto/blob/archive/evidence-20261030/evidence/HANDOFF_ROUND3_20261019.md)。

第 4 轮已验证源码 **bd6f85b4a75201e6ed06154dbe6b70b5dd0a38f7** 通过三组工作流、八个作业，包括在所有适用原生、移动和真实浏览器入口执行的 42 项新增语法/字节/时间/错误向量。详见[交接](https://github.com/21Z121Z1/LibLivePhoto/blob/archive/evidence-20261030/evidence/HANDOFF_ROUND4_20261019.md)、[终态收据](https://github.com/21Z121Z1/LibLivePhoto/blob/archive/evidence-20261030/evidence/platform-bd6f85b.json)和[剩余边界](https://github.com/21Z121Z1/LibLivePhoto/blob/archive/evidence-20261030/evidence/REMAINING_WORK.md)。该历史记录对原生相册/照片和完整 ICC/AAC/渲染/设备兼容性仍标为未验证或部分验证。

当前维护者确认的实机状态见[兼容性记录](COMPATIBILITY.zh-CN.md#实机验证)。
