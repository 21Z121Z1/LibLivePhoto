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

报告以 JSON 格式写入标准输出。

### 提取视频

```sh
./target/debug/llp extract web/public/demo/motion-photo.jpg \
    --video --out llp-demo-extracted
```

命令会在 `--out` 指定的路径创建目录。

### 生成动态照片并检查结构

```sh
./target/debug/llp build web/public/demo/cover.jpg \
    --movie web/public/demo/motion.mp4 --time 13/16 \
    --target google-jpeg --out llp-demo-built
./target/debug/llp check llp-demo-built/assetMP.jpg
```

`llp check` 校验容器结构。

## 格式支持

| 格式 | 读取 | 提取 | 生成 |
| --- | --- | --- | --- |
| Android 动态照片（JPEG） | 支持 | 支持 | `google-jpeg` |
| Android 动态照片（HEIF `mpvd`） | 支持 | 支持 | `google-heif` |
| Android 动态照片（AVIF `mpvd`） | 支持 | 支持 | `google-avif` |
| Apple 实况照片（JPEG/HEIF + MOV） | 支持 | 支持 | `apple` |
| Apple 实况照片（`.pvt` 目录） | 支持 | 支持 | `apple-pvt` |
| 三星 SEF JPEG（106/107） | 支持 | 支持 | `samsung-jpeg-sef`，要求封面时间未知 |
| 旧版 Google MicroVideo | 支持 | 支持 | 转为 Android 动态照片 |
| OPlus ColorOS JPEG | 支持 | 支持 | `google-jpeg` 或 OPlus JPEG（Rust） |
| 小米 Android 风格 JPEG | 支持 | 支持 | `google-jpeg` |
| vivo 单文件 JPEG | 支持 | 支持 | `google-jpeg` 或 vivo JPEG（Rust） |
| vivo 照片 + MP4 配对文件 | Rust | 内嵌数据流（Rust） | vivo JPEG + MP4（Rust） |
| 带 `LIVE_` 尾部的荣耀 JPEG | 支持 | 支持 | `google-jpeg` |

各格式的具体要求和 Cargo 特性 `experimental-vendors` 见[格式支持](FORMAT_SUPPORT.zh-CN.md)。

## 使用边界

- 轨道重封装要求输入为非分片 MP4 或 MOV，且不含顶层 `sidx` 盒。
- 解析在内存中完成。`llp` 和共享接口的输入总量上限为 128 MiB，Android 服务为 32 MiB。
- 0.1 系列正式支持 Rust 核心库和 `llp`。
  C/JNI、Android AAR、Swift、WASM 绑定和 `xdremux-compat` 仍处于实验阶段。

## 文档与许可

- [命令行](CLI.zh-CN.md) · [格式支持](FORMAT_SUPPORT.zh-CN.md) · [兼容性](COMPATIBILITY.zh-CN.md)
- [原生 SDK](NATIVE_SDK.zh-CN.md) · [Java/JNI](java/README.zh-CN.md) · [Android](android/README.zh-CN.md) · [Swift](apple/README.zh-CN.md) · [WASM](web/README.zh-CN.md)
- [验证记录](docs/VERIFICATION.zh-CN.md) · [更新记录](CHANGELOG.zh-CN.md) · [发布说明](RELEASING.zh-CN.md) · [许可证](LICENSE)
