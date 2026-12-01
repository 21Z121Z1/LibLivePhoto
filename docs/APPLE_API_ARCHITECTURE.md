# Apple public API architecture

[简体中文](APPLE_API_ARCHITECTURE.zh-CN.md)

Rust handles byte ranges, pairing, exact time, orientation and color metadata, structural checks, and composition. Swift uses the versioned inspection manifest and wraps the platform APIs. The host owns authorization, rendering choices, and publication.

```mermaid
flowchart TB
    A["Local motion photo files"] --> B["Rust parsing and validation"]
    B --> C["Inspection manifest v1 and original media"]
    C --> D["WASM worker and browser preview"]
    C --> E["Swift manifest and PhotoKit adapter"]
```

## Public API mapping

| Platform API | Adapter contract |
| --- | --- |
| `PHLivePhoto` | `PhotoKitAdapter.load` calls `request(withResourceFileURLs:placeholderImage:targetSize:contentMode:resultHandler:)` with the chosen still and paired video URLs. It cancels the native request on cancellation, skips degraded intermediate callbacks, and delivers one terminal result. The Rust reader checks declared Apple identifiers. `Input::Parts` records an association supplied by the host. |
| `PHAsset`, `PHAssetResource`, and `PHAssetResourceManager` | `resources(for:)` lists all resources for an asset or live photo. `export` reads the item chosen by the host, including photo, paired video and adjustment data, with progress, cancellation, and a byte limit. Network access is opt-in. Export requires a new path and an I/O failure can leave partial output. A library asset requires the host's authorized access. |
| `PHAssetCreationRequest` | `importPair` submits a `.photo` and a `.pairedVideo` in one Photos transaction with `shouldMoveFile=false`. The caller obtains add permission before calling. The result is a local asset identifier. Once submitted, the native commit is non-cancellable. |
| `PHLivePhotoView` | iOS and macOS `NativePlayback` wrap the system view with full and hint playback, mute, and playback start/end state. Keep the wrapper alive for playback callbacks. iOS exposes the system playback gesture. The macOS capability reports the gesture accessor as unavailable. |
| `PHLivePhotoEditingContext` | `PhotoKitAdapter.editingInput` requests an authorized input. `NativeEditingSession` forwards the frame processor and audio volume, produces previews, and saves `PHContentEditingOutput` with host adjustment data. Preview and save are serialized per context. The host commits to the same asset via `PhotoKitAdapter.commitEdit` with prior authorization. |
| `AVCapturePhotoOutput` | `LiveCaptureRequest` and iOS `CaptureContract.settings` validate the local movie destination and whether Live Photo output is supported and enabled. The host owns the session, device configuration, permissions, and delegate lifetime, and joins photo/video completion for one request. The portable adapter reports capture and private Photos effects as unavailable. |
| LivePhotosKit Player | `configureLivePhotosKitPlayer` takes a host-provided Player and `HTMLVideoElement`. Set `photoSrc`, `videoSrc`, `photoTime` and `frameTimes` explicitly in this path. URL-backed playback can use timing from a MOV, and `metadataVideoSrc` may point at the original MOV separately. Missing photo or frame timing causes an error. |

Apple references: [PHLivePhoto](https://developer.apple.com/documentation/photos/phlivephoto) · [PHAssetResourceManager](https://developer.apple.com/documentation/photos/phassetresourcemanager) · [PHAssetCreationRequest](https://developer.apple.com/documentation/photos/phassetcreationrequest) · [PHLivePhotoView](https://developer.apple.com/documentation/photosui/phlivephotoview) · [PHLivePhotoEditingContext](https://developer.apple.com/documentation/photos/phlivephotoeditingcontext) · [AVCapturePhotoOutput](https://developer.apple.com/documentation/avfoundation/avcapturephotooutput) · [LivePhotosKit Player](https://developer.apple.com/documentation/livephotoskitjs/livephotoskit.player)

## Inspection manifest and operation lifetime

`liblivephoto-bridge::inspect` accepts the core `Input` variants and returns an owned inspection manifest and exact still and video bytes. The native JSON example and WASM worker share that implementation. In the manifest, 64-bit times, extents and durations are decimal strings. Timescales are positive integers. Swift keeps the numerator as `Int64` and scale as `UInt32`, and `CMTime` requires a scale that fits positive `Int32`. JavaScript converts to seconds at the playback boundary.

`video_frame_times` and `MotionPhoto::frame_times` read `stts` and signed or unsigned `ctts`. They preserve decode-order sample indices, sort by presentation time, and project unit-rate edits, including empty edits. Movie and media timescales must combine exactly. The parser bounds sample and edit iteration and allocation. Overflow, fragmentation, missing sample tables, and other edit rates produce an unavailable timing result in the manifest. The original movie remains extractable. Frame timing follows the sample tables. For Android output, 1/3 second fails exact integer-microsecond conversion.

The Rust bridge reports Parse, Validate, Extract, and Complete phases and checks cancellation between phases. The browser reports actual bytes while reading and indeterminate progress during parsing. On cancel or replacement, it aborts readers, terminates the worker, and discards stale results. Replacement and page disposal revoke media URLs.

`NativeOperation` publishes progress and exactly one terminal result. It preserves native errors or typed adapter failures. Library changes and export writes begin at an explicit commit boundary. `cancel()` returns `false` after that boundary.

## Browser preview

The [web demo](../web/README.md) accepts a supported single file, an Apple pair with matching declared identifiers, or a still and movie explicitly associated by the caller. It displays exact resource ranges, photo and sample times, diagnostics, and observed color and orientation. Original still and video bytes are available for download. Missing declarations stay unknown.

Use keyboard or media controls to select the cover or video, play/pause, mute, seek to photo time, or step through actual samples. A labelled preview cover can come from a decoded frame at photo time or a user-supplied JPEG/PNG. The original still stays available. HEIC/HEVC support depends on the browser and system decoders. When preview fails, extraction remains available and the user can supply a compatible local preview.

The server binds to `127.0.0.1`, serves static files through GET and HEAD, and processes inputs in the browser. The demo uses its own HTML controls and local assets. The optional Player binding uses the host's LivePhotosKit instance.

## Platform tests

- The synthetic cover is frame 13 at `13/16` second. Android XMP stores `812500/1000000` and the Apple metadata track stores `1625/2000`. Browser tests compare their exact times, frame positions, extracted MP4 bytes, and decoded pixels. Pair validation, missing timing, decoder failures, cancellation, keyboard use, and mobile layout have separate cases. [Browser tests](../web/tests/browser.spec.js)
- The macOS test suite loads the bundled local pair in PhotoKit, compares exported photo and paired-video bytes, and exercises native view lifecycle. The iOS Simulator harness runs Swift against the linked static Rust C ABI for parsing, exact time, original movie extraction, AGTM, and errors. [Platform test record](https://github.com/21Z121Z1/LibLivePhoto/blob/2fb54887aba91c0fbb607120038b93afc7dca8f0/evidence/mobile-and-sdk-d5729c7.json)
- For native library import and editing, physical HDR playback and gestures, or camera capture, use an authorized library and device. The Playwright suite targets Chromium/Chrome. The LivePhotosKit unit test checks values supplied to a host Player. [Apple setup](../apple/README.md) · [Device verification](COMPATIBILITY.md#device-verification)
