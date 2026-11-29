# Format support

Statuses refer to the contracts below. A vendor name does not establish device support.

| Contract | Read | Write | Structural validation | Original consumer |
| --- | --- | --- | --- | --- |
| Android 1.0 JPEG directory | Real fixtures | Round-trip, media and time comparisons | Tests and malformed cases | Unverified |
| Android HEIF `mpvd` | Real fixtures | Append-only metadata; item and time comparisons | Tests and malformed cases | Unverified |
| Apple JPEG/HEIF + MOV pair | Original iPhone 15 pair and generated fixtures | Pairing metadata; exact timeline; media comparisons | Pairing and supported timed metadata | Unverified |
| Legacy Google MicroVideo | Synthetic contract tests | Android conversion and source copy | Bounds and directory checks | Unverified |
| OPlus ColorOS 15/16 extensions | Original fixtures, including dual streams | Source copy; explicit sidecar conversion | LPEX, topology and boundary tests | Unverified |
| Samsung SEF 106/107 | Original direct and pointer records, including versionless HEIF | JPEG direct SEF with no known time; explicit unmapped policy | Directory and malformed tests | Unverified |
| Xiaomi Android-style Live Photo | One public original + five `Xiaomi 18 Pro` Ultra HDR originals (5/5 zero diagnostics) | Standard Android JPEG target (preserves GainMap, MPF & `APP2`–`APP5`) | Standard contract checks | `com.miui.gallery` 5.4.3.12-1116-global (`5040312`) static (JPEG-only; no HEIF `mpvd`) |
| vivo Android-style single file | Two original fixtures + vivo S60 sample; preserves `VCamera:*` XMP | Standard Android target & vivo profile (`write_vivo_single_file`, JPEG-only, `VCamera:*`, `transferPicExtendData`, EXIF Tag 700 sync) | Standard contract checks + `VCamera:*` & round-trip tests | `com.vivo.gallery` 11.0.6.9 static + on-device check (JPEG supported; HEIF Motion Photo unsupported) |
| vivo dual/portrait experiment | Dual-file reader (`parse_vivo_pair`), 47B/59B `refocusAlgoSource`, `MediaExtendStream` (`65537`/`196609`), `iosVersion`/`newCoverTime`/`imageTime` | Reference-free (`write_vivo_pair_minimal`, v2203, <10240B) & optional-stream profile writer | Synthetic round-trip, stream, time & limit tests | `com.vivo.gallery` 3.2.10.3 & 11.0.6.9 static; on-device confirmed HEIF Motion Photo unsupported |
| Xiaomi portrait/depth | No original corpus | No dedicated writer | Unknown bytes can be preserved | Unverified |
| HarmonyOS MovingPhoto | Platform API researched | Caller-owned platform integration | No private on-disk contract claimed | Unverified |
| Huawei/Honor private dialect; Android AVIF | No matching original corpus | No dedicated writer | Not claimed | Unverified |

Fixtures do not cover all firmware, modes, codecs or metadata encodings. Strict mode
requires the implemented standard contract or explicit Apple pairing. Compatible
mode can use a valid SEF directory when the Android directory is not usable.
Forensic mode reports recovered provenance and does not invent a timestamp.

The Apple time reader supports the evidenced `mebx` still-time edit-list forms.
Other timed metadata encodings, fragmented movie remux and unsupported edit lists
remain explicit limits. `MotionPhoto::open` still takes a bounded full-file snapshot.
`MotionPhotoIndex` provides bounded `Read + Seek` indexing for standard JPEG/HEIF
directories and movie box headers; it does not parse sample tables or resolve private
vendor topology. `extract_movie` copies the indexed range to a writer.
`ConversionPlan::execute_to` borrows unchanged source/sidecar/video bytes; Android
metadata is buffered, and Apple/SEF generated containers remain buffered.

The repository contains synthetic test vectors and hashes of external originals.
It does not redistribute the external photos or proprietary components.
