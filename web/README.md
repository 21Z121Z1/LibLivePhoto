# Local Live Photo lab

[简体中文](README.zh-CN.md)

The experimental WASM binding parses motion photos, extracts original media, and reports exact sample timing. The lab runs on loopback and processes files in the browser.

## Build and run

Use stable Rust, Node 22+ (CI uses Node 24), and `wasm-bindgen-cli 0.2.104`. Run from the repository root:

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.104 --locked
npm ci --prefix web --ignore-scripts
npm --prefix web run build
npm --prefix web run dev
```

Open `http://127.0.0.1:4173`, then choose your files or try a bundled sample. To combine an ordinary still and video, select the explicit association checkbox. The lab accepts up to 128 MiB total. Starting, replacing, or cancelling an input releases old object URLs and discards late reads, fetches, and seeks.

HEIC/HEVC preview uses the browser's platform decoders. If preview fails, choose a labelled video-frame cover or supply a JPEG/PNG cover up to 20 MiB. Downloads retain the original bytes. To supply a LivePhotosKit Player, use `configureLivePhotosKitPlayer` in `src/timing.js`. It passes `photoTime` and `frameTimes` explicitly for an `HTMLVideoElement` and accepts the original MOV URL as `metadataVideoSrc`.

## Call the shared WASM API

After the build, use `web/dist/operation-pkg/liblivephoto_interface.js` in a browser or `web/dist/operation-node/liblivephoto_interface.js` in Node. Initialize the browser module with its default export before calling `process_operation`. The lab's separate `pkg/liblivephoto_bridge.js` module provides the inspection worker API.

From the repository root, run the Node entry point against the demo JPEG:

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

The operation returns owned LLP1 bytes with a JSON report and raw file payloads. It reads up to 1 MiB of request JSON. See the [LLP1 layout](../docs/NATIVE_SDK.md#c-abi-and-llp1).

## Samples and tests

```sh
npm --prefix web test
cd web
BROWSER_EXECUTABLE=/usr/bin/google-chrome npm run test:browser
```

Playback tests require H.264 and AAC decoding. Use Chrome as above, or set `BROWSER_EXECUTABLE=/usr/bin/chromium` for a Chromium build with those codecs. For WASM contract tests with Playwright's bundled Chromium, run `npx playwright install chromium` and `npm run test:browser -- tests/syntax.spec.js tests/vendor.spec.js` from `web/`. Playwright writes results and screenshots under `web/test-results`. See [Apple/Web CI](../.github/workflows/apple-web.yml).

- `public/demo` contains CC0-1.0 generated geometric media. Sample timing and SHA-256 values are in [demo provenance](public/demo/provenance.json). Regenerate from the repository root with `python3 scripts/generate_web_demo.py`, Pillow, ffmpeg, and Cargo on `PATH`.
- `public/acceptance` contains CC0-1.0 media with stereo 440 Hz AAC over the same H.264 scene, x265 HEVC/HEIC cases, and a JPEG2000 MOV for the browser codec error test. The generator creates new files. See [acceptance media provenance](public/acceptance/provenance.json).
- Seven UI tests check compositor `requestVideoFrameCallback` media time at the exact photo frame, AAC decoding, still/video decoder errors, original-byte downloads, URL disposal, and cancellation and replacement.

See the [project README](../README.md) and [Apple API mapping](../docs/APPLE_API_ARCHITECTURE.md).
