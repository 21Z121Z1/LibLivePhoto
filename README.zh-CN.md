# LibLivePhoto

[English](README.md)

LibLivePhoto 提供安全的 Rust 库（`unsafe_code = "forbid"`）和 `llp` 命令行工具，
可查看 Apple 实况照片、Android 动态照片和三星 SEF 文件的结构，提取原始媒体并生成新文件，无需转码。
最低支持 Rust 1.88，采用 Apache-2.0 许可证。

## 快速开始

### 命令行

```sh
git clone https://github.com/21Z121Z1/LibLivePhoto.git
cd LibLivePhoto
cargo build --locked -p liblivephoto-cli
./target/debug/llp version
```

预编译的 `llp` 随 SDK 压缩包发布，见 [GitHub Releases](https://github.com/21Z121Z1/LibLivePhoto/releases)。

### Rust 库

在与 `LibLivePhoto` 目录同级的 Cargo 项目中使用以下路径依赖。

```toml
[dependencies]
liblivephoto = { path = "../LibLivePhoto/crates/liblivephoto" }
```

```rust,no_run
use liblivephoto::{Input, MotionPhoto, ParseOptions};
use std::fs::{self, File};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let input = fs::read("../LibLivePhoto/web/public/demo/motion-photo.jpg")?;
    let photo = MotionPhoto::parse(Input::SingleFile(&input), ParseOptions::compatible())?;
    let output = File::create_new("video.mp4")?;
    photo.extract(photo.motion_video(), output)?;
    Ok(())
}
```

## 命令行示例

在 `LibLivePhoto` 仓库根目录运行这些示例。

### 查看文件信息

```sh
./target/debug/llp parse web/public/demo/motion-photo.jpg
```

报告以 JSON 格式写入标准输出，包含资源、照片时间及容器级 `layoutInvariants` 和 `videoSummary`。

### 提取视频

```sh
./target/debug/llp extract web/public/demo/motion-photo.jpg \
    --video --out llp-demo-extracted
```

命令会在 `--out` 指定的路径创建目录。

### 有界流式探测

```sh
./target/debug/llp probe web/public/demo/motion-photo.jpg
```

`probe` 通过可 seek 文件读取有界容器结构，报告格式、方言、静图/视频区间、文件大小和实际读取字节数。对于支持的单文件操作，本地文件超过 32 MiB 时可使用流式路径。

### 解包与读取 XMP

```sh
./target/debug/llp demux web/public/demo/motion-photo.jpg --out llp-demo-demuxed
./target/debug/llp strip web/public/demo/motion-photo.jpg --out llp-demo-still
./target/debug/llp xmp web/public/demo/motion-photo.jpg
```

`demux` 输出静图与视频，`strip` 只输出静图，不重编码静图；`xmp` 支持容器或原始 XMP。

### 生成动态照片并检查结构

```sh
./target/debug/llp build web/public/demo/cover.jpg \
    --movie web/public/demo/motion.mp4 --time 13/16 \
    --target google-jpeg --out llp-demo-built
./target/debug/llp check llp-demo-built/assetMP.jpg
```

## 格式支持

| 格式 | 读取 | 提取 | 生成 |
| --- | --- | --- | --- |
| Android 动态照片（JPEG、HEIF `mpvd`、AVIF `mpvd`） | 支持 | 支持 | `google-jpeg`、`google-heif`、`google-avif` |
| Apple 实况照片（JPEG/HEIF + MOV、`.pvt`） | 支持 | 支持 | `apple`、`apple-pvt` |
| 三星 SEF JPEG（106/107） | 支持 | 支持 | `samsung-jpeg-sef` |
| 旧版 Google MicroVideo | 支持 | 支持 | 转为 Android 动态照片 |
| OPlus / vivo / 小米 JPEG | 支持对应布局 | 支持 | `oplus-jpeg`、`vivo-jpeg`、`vivo-pair`、`xiaomi-jpeg` |
| 荣耀、华为、魅族、中兴扩展 | 部分支持 | 部分支持 | 标准目标 |

输入布局和各写入目标的要求见[格式支持](docs/FORMAT_SUPPORT.zh-CN.md)。

厂商 JPEG 目标在默认构建中可用；`vivo-pair` 需要调用方提供配对标识。`TargetProfile::recommended_for_manufacturer` 提供基于厂商与静图 MIME 的推荐，不代表真实设备相册验收。

## 使用边界

- 轨道重封装要求输入为非分片 MP4 或 MOV，且不含顶层 `sidx` 盒。
- 旧内存快照路径上限为 128 MiB，Android 服务为 32 MiB。受支持的单文件流式路径上限为 2 GiB；元数据与客户端响应预算仍独立。
- 0.1 系列正式支持 Rust 核心库和 `llp`。
  C/JNI、Android AAR、Swift、WASM 绑定和 `xdremux-compat` 仍处于实验阶段。

## 文档与许可

- [命令行](docs/CLI.zh-CN.md) · [格式支持](docs/FORMAT_SUPPORT.zh-CN.md) · [兼容性](docs/COMPATIBILITY.zh-CN.md)
- [原生 SDK](docs/NATIVE_SDK.zh-CN.md) · [Java/JNI](java/README.zh-CN.md) · [Android](android/README.zh-CN.md) · [Swift](apple/README.zh-CN.md) · [WASM](web/README.zh-CN.md)
- [验证记录](docs/VERIFICATION.zh-CN.md) · [更新记录](CHANGELOG.zh-CN.md) · [发布说明](docs/RELEASING.zh-CN.md) · [许可证](LICENSE)
