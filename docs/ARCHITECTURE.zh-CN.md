# 架构

[English](ARCHITECTURE.md)

LibLivePhoto 将不可变输入解析成[资产图](ASSET_MODEL.zh-CN.md)。转换计划借用资产图，返回输出缓冲区、资源处理结果和保留情况。怎样落盘、是否原子替换，由调用方决定。

## Crate 分工

| Crate | 职责 |
| --- | --- |
| `liblivephoto-format` | 无依赖的有界读取、错误类型、FourCC、JPEG 段、原始 EXIF 和 BMFF 结构。 |
| `liblivephoto` | 资产检查、Android XMP、Apple 配对、提取、结构验证、转换与厂商扩展。OPlus LPEX 和三星 SEF 共用容器读取器。 |
| `liblivephoto-bridge` | 为预览适配层生成独立持有的检查清单和原始媒体字节。 |
| `liblivephoto-interface` | CLI、原生接口与 WASM 共用的操作实现，为绑定编码 LLP1 响应。 |
| `liblivephoto-native` 和 `liblivephoto-cli` | 分别提供 C/JNI 边界和负责文件输出的命令行工具。 |

格式读取器统一放在共享 crate，供各适配层复用，也可由 XDRemux 重导出。编解码、HDR、防抖、Vision 推理和平台图库接入由 XDRemux 决定。核心处理编码样本与元数据。Apple 几何参数由宿主显式传入。

## 转换与输出

解析器可借用字节，也可读入有大小限制的文件快照。资产保留不可变的源数据视图。存在阻断项的计划无法执行。调整输入或目标后，重新建立计划。

`pvt` 模块按限额读取 Apple 目录，也可用规定的成员名和 XML 补充 plist 打包已校验的配对文件。打包保留原配对字节，输出目录由调用方指定。见[格式布局](FORMAT_SUPPORT.zh-CN.md)和[转换策略](COMPATIBILITY.zh-CN.md#转换策略)。

## 元数据改写

- HEIF 追加新元数据和生效的 `meta`，保留原有编码图像项的位置。
- JPEG 元数据改变段位置时，写入器调整 MPF 相对偏移。
- Apple MOV 配对保留媒体偏移，追加定时元数据和生效的 `moov`。
- 原始 EXIF 写入器重定向结构指针，保留未知条目的字节。Apple 配对启用新 MakerNote，并将旧 EXIF 列为无法映射。JPEG 接近段大小上限时，可用最小的生效 EXIF，再按显式侧车策略保存原 EXIF。

生产适配层以字段规则和独立测试样本为依据。厂商观察、限额和待确认字段见[研究笔记](research.zh-CN.md)。
