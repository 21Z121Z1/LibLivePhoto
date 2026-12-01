# Apple 公开 API 架构

[English](APPLE_API_ARCHITECTURE.md)

Rust 负责字节区间、配对、精确时间、方向与色彩元数据、结构检查和转换。Swift 使用有版本号的检查清单，并封装系统框架。权限、渲染策略和文件输出由宿主负责。

```mermaid
flowchart TB
    A["Local motion photo files"] --> B["Rust parsing and validation"]
    B --> C["Inspection manifest v1 and original media"]
    C --> D["WASM worker and browser preview"]
    C --> E["Swift manifest and PhotoKit adapter"]
```

## 公开 API 映射

| 平台 API | 适配层约定 |
| --- | --- |
| `PHLivePhoto` | `PhotoKitAdapter.load` 将选中的静图和配对视频 URL 传给 `request(withResourceFileURLs:placeholderImage:targetSize:contentMode:resultHandler:)`。取消时撤销原生请求，跳过降级的中间结果，最终只回调一次。Rust 读取器校验 Apple 文件内声明的标识符。`Input::Parts` 记录宿主显式指定的关联。 |
| `PHAsset`、`PHAssetResource`、`PHAssetResourceManager` | `resources(for:)` 列出资产或实况照片的完整资源。`export` 导出宿主选定的照片、配对视频或调整数据等资源，受进度、取消及字节上限约束。联网由调用方显式允许。导出须使用新路径，I/O 出错时可能留下部分文件。读取图库资产须有宿主已取得的权限。 |
| `PHAssetCreationRequest` | `importPair` 在一次图库事务中提交 `.photo` 和 `.pairedVideo`，设置 `shouldMoveFile=false`。调用前宿主应取得添加权限，成功后返回资产的本地标识符。原生提交开始后便不可取消。 |
| `PHLivePhotoView` | iOS 和 macOS 的 `NativePlayback` 封装系统视图，提供完整播放、提示播放、静音及开始/结束状态。播放期间保留包装对象以接收回调。iOS 提供系统播放手势，macOS 的能力查询报告手势访问接口不可用。 |
| `PHLivePhotoEditingContext` | `PhotoKitAdapter.editingInput` 请求已授权的编辑输入。`NativeEditingSession` 转发帧处理器和音量，可预览或用宿主的调整数据保存 `PHContentEditingOutput`。同一上下文的预览和保存串行执行。宿主取得权限后，通过 `PhotoKitAdapter.commitEdit` 把输出提交给同一个资产。 |
| `AVCapturePhotoOutput` | `LiveCaptureRequest` 和 iOS 的 `CaptureContract.settings` 校验本地视频输出路径、实况照片输出能力及启用状态。会话、设备配置、权限和代理生命周期由宿主管理，宿主按同一请求汇总照片和视频的完成结果。可移植适配层将拍摄和 Photos 私有效果报告为不可用。 |
| LivePhotosKit Player | `configureLivePhotosKitPlayer` 使用宿主提供的 Player 和 `HTMLVideoElement`，显式设置 `photoSrc`、`videoSrc`、`photoTime` 和 `frameTimes`。以 URL 播放时可从 MOV 取得时间，`metadataVideoSrc` 也可单独指向原始 MOV。照片时间或帧时间缺失时会报错。 |

Apple 参考文档：[PHLivePhoto](https://developer.apple.com/documentation/photos/phlivephoto) · [PHAssetResourceManager](https://developer.apple.com/documentation/photos/phassetresourcemanager) · [PHAssetCreationRequest](https://developer.apple.com/documentation/photos/phassetcreationrequest) · [PHLivePhotoView](https://developer.apple.com/documentation/photosui/phlivephotoview) · [PHLivePhotoEditingContext](https://developer.apple.com/documentation/photos/phlivephotoeditingcontext) · [AVCapturePhotoOutput](https://developer.apple.com/documentation/avfoundation/avcapturephotooutput) · [LivePhotosKit Player](https://developer.apple.com/documentation/livephotoskitjs/livephotoskit.player)

## 检查清单与操作生命周期

`liblivephoto-bridge::inspect` 接受核心的 `Input` 变体，返回自持有的检查清单以及静图和视频的原始字节。原生 JSON 示例与 WASM worker 共用该实现。清单中的 64 位时间、区间和时长用十进制字符串表示，时间尺度是正整数。Swift 以 `Int64` 和 `UInt32` 保留原值，转换成 `CMTime` 时尺度必须能放进正 `Int32`。JavaScript 到播放时才转成以秒为单位的浮点数。

`video_frame_times` 和 `MotionPhoto::frame_times` 读取 `stts` 和有符号或无符号的 `ctts`，保留解码顺序的样本索引，再按呈现时间排序，并应用包括空编辑在内的单位速率编辑。影片与媒体的时间尺度须能精确换算。解析器限制样本和编辑项的遍历次数与分配量。溢出、分片、缺少样本表或其他编辑速率时，清单会将帧时间标为不可用。原影片仍可提取。帧时间以样本表为准。Android 写入会拒绝无法换成整数微秒的 1/3 秒。

Rust 桥接层报告解析、验证、提取和完成四个阶段，在阶段之间检查取消。浏览器在读取时报告实际字节数，解析时显示不确定进度。取消或替换输入时，页面会中止读取、结束 worker 并丢弃过期结果。替换素材或关闭页面时释放媒体 URL。

`NativeOperation` 上报进度并只返回一次终态，错误保留原生错误或适配层的类型化错误。图库变更和导出写入都有明确的提交点，越过提交点后 `cancel()` 返回 `false`。

## 浏览器预览

[Web 演示](../web/README.zh-CN.md)接受受支持的单文件、声明标识符相符的 Apple 配对，以及调用方显式关联的静图与视频。页面显示精确的资源区间、照片和样本时间、诊断及读取到的方向和色彩信息，并提供原样下载。缺少的声明保持未知。

可通过媒体控件或键盘切换封面与视频、播放、暂停、静音、跳到照片时间或按样本逐帧查看。兼容封面可使用照片时间处解码的帧，也可由用户指定 JPEG/PNG，页面会标记封面来源，并继续提供原静图。HEIC/HEVC 预览取决于浏览器及系统解码器。预览失败后仍可提取原始字节，也可以另外提供可预览的本地素材。

本地服务器绑定 `127.0.0.1`，通过 GET 和 HEAD 提供静态文件。输入在浏览器内处理。演示使用自己的 HTML 控件和本地素材，可选的绑定由宿主提供 LivePhotosKit Player。

## 平台测试

- 合成素材用第 13 帧作为封面，对应 `13/16` 秒。Android XMP 记为 `812500/1000000`，Apple 元数据轨道记为 `1625/2000`。浏览器测试比较精确时间、帧位置、提取出的 MP4 字节以及解码像素。配对、缺少时间、解码失败、取消、键盘和移动端布局各有用例。见[浏览器测试](../web/tests/browser.spec.js)。
- macOS 测试用 PhotoKit 加载本地配对，比较导出照片与配对视频的字节，并检查原生视图生命周期。iOS 模拟器测试在 Swift 中调用静态链接的 Rust C ABI，覆盖解析、精确时间、原视频提取、AGTM 和错误。见[平台测试记录](https://github.com/21Z121Z1/LibLivePhoto/blob/2fb54887aba91c0fbb607120038b93afc7dca8f0/evidence/mobile-and-sdk-d5729c7.json)。
- 图库导入与编辑、实机 HDR 播放与手势及相机拍摄应使用有权限的图库和设备测试。Playwright 套件使用 Chromium 或 Chrome。LivePhotosKit 单测检查传给宿主 Player 的字段。见 [Apple 接入](../apple/README.zh-CN.md)与[实机验证](COMPATIBILITY.zh-CN.md#实机验证)。
