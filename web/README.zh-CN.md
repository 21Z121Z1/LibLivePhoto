# 本地实况照片实验页

[English](README.md)

实验性 WASM 绑定可解析动态照片、提取原始媒体，并给出精确的样本时间。实验页通过回环地址访问，在浏览器内处理文件。

## 构建和运行

使用稳定版 Rust、Node 22+（CI 使用 Node 24）以及 `wasm-bindgen-cli 0.2.104`。从仓库根目录执行：

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.104 --locked
npm ci --prefix web --ignore-scripts
npm --prefix web run build
npm --prefix web run dev
```

打开 `http://127.0.0.1:4173`，选择文件或试用内置示例。使用普通静图和视频时，勾选显式关联选项。实验页接收合计最多 128 MiB 的文件。启动、替换或取消输入会释放上一次的对象 URL，并丢弃迟到的读取、请求和寻帧结果。

HEIC/HEVC 预览使用浏览器和系统的解码能力。预览失败时，可选用有标记的视频帧作为封面，也可提供不超过 20 MiB 的 JPEG/PNG 封面。下载仍保留原始字节。接入自己的 LivePhotosKit Player 时，用 `src/timing.js` 的 `configureLivePhotosKitPlayer` 为 `HTMLVideoElement` 传入 `photoTime` 和 `frameTimes`，并可将原始 MOV 的 URL 传给 `metadataVideoSrc`。

## 调用共享 WASM 接口

构建完成后，浏览器使用 `web/dist/operation-pkg/liblivephoto_interface.js`，Node 使用 `web/dist/operation-node/liblivephoto_interface.js`。在浏览器中先调用模块的默认导出完成初始化，再调用 `process_operation`。实验页的检查 worker 单独使用 `pkg/liblivephoto_bridge.js`。

从仓库根目录运行 Node 示例，读取演示 JPEG：

```sh
node - <<'NODE'
const { readFileSync } = require('node:fs');
const { process_operation } = require('./web/dist/operation-node/liblivephoto_interface.js');

const input = readFileSync('web/public/demo/motion-photo.jpg');
const reply = Buffer.from(process_operation('{"action":"parse"}', input, new Uint8Array()));
if (reply.toString('ascii', 0, 4) !== 'LLP1') throw new Error('Invalid LLP1 response');
const report = JSON.parse(reply.toString('utf8', 8, 8 + reply.readUInt32BE(4)));
if (!report.success) throw new Error(JSON.stringify(report.metadata));
console.log(report.metadata.photoTime);
NODE
```

接口返回独立持有的 LLP1 字节，包含 JSON 报告和原始文件载荷，请求 JSON 最多 1 MiB。见 [LLP1 布局](../docs/NATIVE_SDK.zh-CN.md#c-abi-和-llp1)。

## 样本和测试

```sh
npm --prefix web test
cd web
BROWSER_EXECUTABLE=/usr/bin/google-chrome npm run test:browser
```

播放测试要求浏览器能解码 H.264 和 AAC。可用上述 Chrome，也可将 `BROWSER_EXECUTABLE=/usr/bin/chromium` 指向具备这两种解码能力的 Chromium。用 Playwright 自带的 Chromium 测 WASM 契约时，在 `web/` 下运行 `npx playwright install chromium` 和 `npm run test:browser -- tests/syntax.spec.js tests/vendor.spec.js`。Playwright 将结果和截图保存在 `web/test-results`。见 [Apple/Web CI](../.github/workflows/apple-web.yml)。

- `public/demo` 存放以 CC0-1.0 发布的几何演示素材。样本时间和 SHA-256 见[演示素材记录](public/demo/provenance.json)。重新生成时在仓库根目录运行 `python3 scripts/generate_web_demo.py`，需要 Pillow、ffmpeg 及 `PATH` 上的 Cargo。
- `public/acceptance` 存放 CC0-1.0 测试媒体，包括在同一 H.264 画面上叠加双声道 440 Hz AAC 的样本、x265 HEVC/HEIC 及用于测试浏览器解码错误的 JPEG2000 MOV。生成器创建新文件。见[测试媒体记录](public/acceptance/provenance.json)。
- 七项页面测试检查合成器 `requestVideoFrameCallback` 报告的准确照片帧时间、AAC 解码、静图和视频解码错误、原样下载、URL 释放，以及取消和替换输入。

另见[项目 README](../README.zh-CN.md)和 [Apple API 映射](../docs/APPLE_API_ARCHITECTURE.zh-CN.md)。
