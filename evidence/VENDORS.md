# Vendor and platform evidence

The matrix separates producer, consumer, bytes and device evidence. The component
versions of a fixture must not be inferred from its device name or EXIF software.
An unknown version remains unknown until a component package or runtime identifies it.

| Family and version | Producer evidence | Consumer evidence | Original byte evidence | Limit |
| --- | --- | --- | --- | --- |
| Apple iPhone 15; component version unknown | Original HEIC/MOV pair | Public Photos resource-pair API | Matching identity, 820/600 time, five tracks | No Photos import/edit/export run |
| Android format 1.0; Pixel 9 Pro XL components unknown | Official format contract and original file | Official contract; Media3 1.3.1/1.8.0 source comparison | JPEG, gain map, primary/secondary video and audio | Reference extractor is not Google Photos acceptance |
| Samsung Galaxy S20/S20 FE; components unknown | Original SEF 106/107 files | Official Motion Photo playback/export procedures | Direct SEF video and HEIF pointer; versionless file | Camera/Gallery implementation and acceptance missing |
| Samsung A34/S23 Ultra/Tab S9; components unknown | Original SEF 107 files | Same documented feature; version-specific behavior unresolved | Direct JPEG and HEIF `mpvd`; `mpv3` record independent of `mpv2` pointer | No claim of identical firmware behavior |
| Samsung XDRemux JPEG corpus; components unknown | Original bytes | Selection between two videos unresolved | Primary `MotionPhoto_Data` and complete `MotionPhoto_AutoPlay` | Unknown generic purpose |
| OPlus ColorOS 15 | Original source fixtures and LPEX | Gallery component missing | Cover time, vendor matrices, opaque suffix | No dedicated Gallery compatibility writer |
| OPlus ColorOS 16 | Original source fixtures and LPEX | Gallery component missing | Two concatenated videos, vendor raw fields | Stream 2 purpose unresolved |
| Xiaomi SDK 0.0.1–0.0.4 snapshots | Official release history | Header/MediaStore detection and extraction APIs | One Android-style original | SDK binary requires authorized repository access |
| Xiaomi SDK 1.0.0–1.0.3 & `com.miui.gallery` 5.4.3.12-1116-global (`5040312`) | Official client guide + five `Xiaomi 18 Pro` (`hongkong`) Ultra HDR JPEG originals | Flutter (`libapp.so`) + Rust (`libapp_gallery.so`, `xmp_helper.rs`) static analysis: L2-Gallery. The native JPEG path requires `MotionPhoto=1`, `Version=1` and nonempty `Mime`. The Dart MicroVideo branch has separate evidence | Standard Android 1.0 + ISO 21496-1 Gain Map + clean `co64` MP4 tail; vendor data in `ExifIFD 0x8897=1`, `MiCamera:XMPMeta`, `APP4 XIAOMI_CUSTOMIZE`, `APP2 XMTH`/`XMDD`, `APP5 CLOUD_WATER` | HEIF `mpvd` unsupported by Gallery 5.4.3.12; portrait depth (`XMDD`/`MotionPhotoDepthMapVersion`) write mapping not claimed |
| vivo Android-style single file (`com.vivo.gallery` 11.0.6.9) | `com.vivo.gallery` 11.0.6.9 static analysis + vivo S60 JPEG sample (`android-v1-sdr-02.jpg`); official capture procedure | `com.vivo.gallery` 11.0.6.9 `MotionPhotoMuxer`/`MotionPhotoXmpParser` (`a80`/`g00`) + on-device check confirming JPEG-only (HEIF Motion Photo unsupported) | Standard Android 1.0 JPEG directory + `VCamera:*` XMP + embedded MP4 `uuid("vivoMediaEStream")` & `uuid("vivoMediaExtInfo")` (`version: 2202/2203`, `motionphoto00010000000000000` / `motionphoto00010001000000000`) | HEIF Motion Photo unsupported by vivo; dual-file/portrait device matrix still limited |
| vivo dual-file & portrait (`com.vivo.gallery` 3.2.10.3 & 11.0.6.9) | `com.vivo.gallery` 3.2.10.3 (`30210003`) & 11.0.6.9 (`110006009`) static analysis + VLiveConvert reference | `MediaExtendInfo`/`MediaExtendStream` (`kd`/`z60`), `LivePhotoBestMoment` (`zc/a`), `LivePhotoUtils` (`yu/a`) | 47B/59B (`refocusAlgoSource`) tail, `< 10240`B JSON (`version: 2012/2203`), `MediaExtendStream` (`65537` cover / `196609` HDR Gain Map), 30/60fps `imageTime`, `newCoverTime`, `iosVersion` | Retained under `experimental-vendors` until matching dual/portrait original corpus and full edit/save/export device runs are recorded |
| HarmonyOS/OpenHarmony MovingPhoto | Official Camera/Media Library platform contracts | MovingPhotoView and MediaAssetManager APIs | No private on-disk original | Platform boundary only |
| Honor JPEG trailers; component version unknown | L1-SDK. Fixed-width `LIVE_` length fields | UNKNOWN | No matching original located; no locally verifiable vendor binary | Vendor-SDK-level claim only. No L3 fixture and no L4 device run. Gallery clauses are marked UNKNOWN. Compatible reader. See [Format support](../FORMAT_SUPPORT.md) |
| Huawei JPEG trailers; component version unknown | L1-SDK. Legacy `LIVE_` fallback field | UNKNOWN | No matching original located; no locally verifiable vendor binary | Vendor-SDK-level claim only. No L3 fixture and no L4 device run. Gallery clauses are marked UNKNOWN. Compatible reader. See [Format support](../FORMAT_SUPPORT.md) |
| Meizu JPEG trailers; component version unknown | L1-SDK. Android directory, MicroVideo and `http://com.meizu.media/camera/2.0` XMP | UNKNOWN | No matching original located; no locally verifiable vendor binary | Vendor-SDK-level claim only. No L3 fixture and no L4 device run. Gallery clauses are marked UNKNOWN. Compatible reader. See [Format support](../FORMAT_SUPPORT.md) |
| ZTE JPEG trailers; component version unknown | L1-SDK. Standard Android directory | UNKNOWN | No matching original located; no locally verifiable vendor binary | Vendor-SDK-level claim only. No L3 fixture and no L4 device run. Gallery clauses are marked UNKNOWN. Compatible reader. See [Format support](../FORMAT_SUPPORT.md) |

## Fixture enforcement

The vendor contracts cite 21 unique fixture digests. Twelve are public. The
pinned [manifest](../fixtures/manifest.json) rows and
`python3 scripts/fixtures.py --fetch` provide them. CI runs the vendor
conformance tests in public strict mode and fails closed when a public digest is
missing or does not match its recorded SHA-256 value. A public-corpus run reports
`fixtures: checked=12 public=12 local_only=0 skipped=9`.

Nine digests are local-only samples. They are not published, and CI does not
enforce them. A local-only file must be supplied at `extra/<sha256>.jpg` under
`LIBLIVEPHOTO_FIXTURE_ROOT`. A full-tree run requires all 21 digests and reports
`fixtures: checked=21 public=12 local_only=9 skipped=0`. See
[Format support](../FORMAT_SUPPORT.md).

## Primary sources

- [Android Motion Photo format 1.0](https://developer.android.com/media/platform/motion-photo-format):
  resources, XMP namespaces, HEIF `mpvd`, exact microsecond time and the optional
  secondary substitution track. The standard does not equate every OEM subvideo.
- [Apple Photos resource-pair API](https://developer.apple.com/documentation/photos/phlivephoto/request(withresourcefileurls:placeholderimage:targetsize:contentmode:resulthandler:)):
  the platform consumer receives still and video resources. This API is outside the library.
- [Samsung support](https://www.samsung.com/us/support/answer/ANS10004858/) and
  [Camera setting guide](https://www.samsung.com/ae/support/mobile-devices/enable-motion-photos-on-my-samsung-phone/):
  Camera generates Motion Photos; Gallery selects frames and exports media. These
  user procedures do not specify SEF offsets or the secondary video's purpose.
- Xiaomi [business guide](https://dev.mi.com/xiaomihyperos/documentation/detail?pId=2000),
  [client guide](https://dev.mi.com/xiaomihyperos/documentation/detail?pId=2003),
  [release history](https://dev.mi.com/xiaomihyperos/documentation/detail?pId=2001):
  SDK 1.0.3 is documented on 2026-01-14; the client guide requires HyperOS Gallery
  versionCode above 407621 and system code at least 816 for third-party production.
  SDK 1.0.2 adds compatibility with the newer Google contract. These are documented
  requirements, not locally tested version combinations.
- OpenHarmony [asset operations](https://github.com/openharmony/docs/blob/master/en/application-dev/media/medialibrary/photoAccessHelper-movingphoto.md)
  and [MovingPhotoView](https://github.com/openharmony/docs/blob/master/en/application-dev/media/medialibrary/movingphotoview-guidelines.md):
  the application constructs a MovingPhoto object and the platform selects resources.
  This does not establish a Huawei private file trailer.
- [vivo capture and playback procedure](https://kefu.vivo.com.cn/robot/imgmsgData/711f0a0b5d2346698d9c1ed297c94c5d/index_1.html),
  dated 2021-05-05: Camera records around the shutter event; Gallery plays the
  video when the user presses the photo. No component version or byte layout is given.

The [versioned reference-consumer comparison](ANDROID_CONSUMER.md) records Media3
source identities and its JPEG resource-selection limits. It does not specify an
OEM Gallery contract.

## Independent and binary research

[ExifTool Samsung](https://github.com/exiftool/exiftool/blob/2200871d9cef988051d2a99d67df3bda6cbb30a8/lib/Image/ExifTool/Samsung.pm)
and exact originals support [the independent SEF specification](SAMSUNG_SEF_SPEC.md).
Production code was written from that byte contract and synthetic vectors.

[VLiveConvert](https://github.com/brovast/VLiveConvert/tree/deec1e7c2470abefad63351247d31f8f04041d2f)
describes vivo footer variants, paired files, `streamdata` and Gallery selection.
Its portrait claims are independent implementation evidence. They are not promoted
to a verified role or writer without originals and a matching consumer.

The user-provided `OPCameraPro_v3.1.10.apk` identifies package
`com.tlsu.opluscamerapro`. It is a third-party camera component, not the OEM Camera
or Gallery. A partial jadx result has 17 decompilation errors. It cannot establish
the firmware producer/consumer contract. Decompiled source and APK bytes remain
in an ignored research directory. No code is translated into Rust.

**Observation (L2-Gallery)** In `com.miui.gallery` 5.4.3.12-1116-global
(`5040312`), the native `src/utils/xmp_helper.rs` path requires JPEG,
`MotionPhoto == 1`, `MotionPhotoVersion == 1` and a nonempty `Mime` value.
The Dart `XmpHelper::getOffsetFromXmpMeta` references `MicroVideoOffset`. Reachability
from the native import path is UNKNOWN. The examined libraries contain no
`mpvd` reference. The private metadata includes
`MotionPhotoDepthMapVersion` and `MotionPhotoThirdParty`. Five real `Xiaomi 18 Pro`
Ultra HDR Motion Photo originals (`1792298868023.jpg` et al.) corroborate this
layout: standard Android 1.0 (`Primary` + `GainMap` + `MotionPhoto`) with clean
`co64`-terminated MP4s and vendor payloads confined to `ExifIFD 0x8897`,
`MiCamera:XMPMeta`, and `APP2`–`APP5` (`XIAOMI_CUSTOMIZE`, `XMTH`, `XMDD`,
`CLOUD_WATER`), all passing `liblivephoto inspect` with zero diagnostics.

The public sample repository permits analysis in its README but has no general
redistribution license. Its files remain outside Git; only paths and SHA-256 values
are recorded in [public-samples.json](public-samples.json). The owned XDRemux corpus
is referenced by a pinned revision and exact digests. No personal metadata is copied
into the evidence documents.

The original Galaxy A34 file declares presentation 2507944/1000000. Its `mvhd`
duration is 25028/10000. The difference is 5144 microseconds. The reader retains
the declared time and reports the header discrepancy. Android remux preserves that
value. Apple composition rejects a marker outside the declared movie timeline.
No Gallery clamping or sample timestamp interpretation is inferred from this file.

## Required missing evidence

No local or searched public corpus contains `MVIMG_194659`, `MVIMG_194654` or
`MVIMG_194703`. Obtain those unedited Xiaomi portrait originals with device,
HyperOS/MIUI, Camera and Gallery versions. They must distinguish a directory item,
HEIF item, internal video track, separate video and portrait depth payload.
The experiment must compare normal playback, portrait use and edit/save/export.

Honor, Huawei, Meizu and ZTE also need original files with their Camera and
Gallery versions. No local or searched public corpus contains a matching trailer.
Those rows stay at vendor-SDK level until an original file and a consumer run are
recorded.

Original Camera/Gallery packages and matching devices are also needed for OPlus,
Samsung, Xiaomi and vivo consumer acceptance. Public docs and community reports do
not close these gaps. Authentication, DRM, encryption and access controls are not
bypassed to acquire components or SDKs.
