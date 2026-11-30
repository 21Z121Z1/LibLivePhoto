# Format support

The table distinguishes library validation and Gallery acceptance.
L1-SDK identifies a vendor contract. L2-Gallery identifies an examined Gallery
path. L3-Fixture identifies an original file. L4-Device identifies a device
observation. UNKNOWN identifies a result without evidence.

| Contract | Read | Write | Structural validation | Original consumer |
| --- | --- | --- | --- | --- |
| Android 1.0 JPEG directory | Real fixtures | Round-trip, media and time comparisons | Tests and malformed cases | Unverified |
| Android HEIF `mpvd` | Real fixtures | Append-only metadata; item and time comparisons | Tests and malformed cases | Unverified |
| Apple JPEG/HEIF + MOV pair | Original iPhone 15 pair and generated fixtures | Pairing metadata; exact timeline; media comparisons | Pairing and supported timed metadata | Unverified |
| Legacy Google MicroVideo | Synthetic contract tests | Android conversion and source copy | Bounds and directory checks | Unverified |
| OPlus ColorOS 15/16 extensions | L3-Fixture. JPEG, LPEX and dual streams | Experimental JPEG writer. Source copy and sidecar conversion | Marker order, MPF pointers, GainMap bytes and repeat writes | L4-Device. Reported editor playback for prior SDR and Ultra HDR outputs. Album import and playback of revised output are UNKNOWN |
| Samsung SEF 106/107 | Original direct and pointer records, including versionless HEIF | JPEG direct SEF with no known time; explicit unmapped policy | Directory and malformed tests | Unverified |
| Xiaomi Android-style Live Photo | L3-Fixture. Six Ultra HDR JPEG originals | Standard Android JPEG directory | Strict parse and round-trip tests | L2-Gallery. Directory path in 4.3.1.15-global and 5.4.3.12-1116-global. Device acceptance is UNKNOWN |
| vivo Android-style single file | L3-Fixture. Two JPEG originals, including vivo S60 | Standard Android JPEG. Experimental vivo JPEG writer | XMP, Tag 700, extension stream and repeat-write tests | L2-Gallery. 11.0.6.9 JPEG path. L4-Device. Prior HEIF check found no playback. Generated JPEG import is UNKNOWN |
| vivo dual-file | Experimental pair reader | Experimental pair writers | Synthetic footer, best-moment suffix, stream, identifier and cover-time tests | L2-Gallery. 3.2.10.3 and 11.0.6.9 footer paths. Device import is UNKNOWN |
| Xiaomi portrait/depth | No original corpus | No dedicated writer | Unknown bytes can be preserved | Unverified |
| HarmonyOS MovingPhoto | Platform API researched | Caller-owned platform integration | No private on-disk contract claimed | Unverified |
| Honor JPEG | Android directory and bounded `LIVE_` trailer in Compatible mode | Standard Android JPEG | Synthetic versioned trailer and extraction test | UNKNOWN |
| Huawei JPEG | Bounded legacy `LIVE_` trailer in Compatible mode | Standard Android JPEG conversion | Synthetic 40-byte trailer and sidecar test | UNKNOWN |
| Meizu JPEG | Android directory, MicroVideo and legacy Meizu XMP in Compatible mode | Standard Android JPEG | Legacy cover and replacement tests | UNKNOWN |
| ZTE JPEG | Standard Android directory | Standard Android JPEG | Directory and repeat-write tests | UNKNOWN |
| Android AVIF | No matching original corpus | No writer | UNKNOWN | UNKNOWN |

Fixtures do not cover all firmware, modes, codecs or metadata encodings. Strict mode
requires the implemented standard contract or explicit Apple pairing. Compatible
mode can use a valid SEF directory when the Android directory is not usable.
Forensic mode reports recovered provenance and does not invent a timestamp.

## Seven-vendor evidence

- **OPlus vendor behavior (L1-SDK)** The writer sets the Google and OPlus XMP
  properties and directory. **Gallery observation
  (L2-Gallery)** `JpegOLiveReader.b` (`classes2.dex`, `0x63a600`) checks the
  first XMP packet and requires `MotionPhoto=1`. In ColorOS Gallery `17024084`,
  `hgu.i` (`0x2fb480`) also reads the directory and MPF during decode.
  `z9p.h` and `z9p.g` write XMP and MPF through separate paths.
  **Fixture observation (L3-Fixture)** All five ColorOS originals in the
  manifest have EXIF, XMP and MPF in that order and use `OLivePhotoVersion=2`.
  **Inference** The writer keeps this fixture profile. EXIF `UserComment` bit 23
  and a single-entry MPF are writer options. The probe provides no evidence that
  it requires these options.
- **vivo vendor behavior (L1-SDK)** The reader finds the related video by
  identifier. The writer sets the same identifier in both components. **Gallery
  observation (L2-Gallery)** 3.2.10.3 `kd/g.l` (`0x2efff0`) replaces old
  extension data and writes the 47-byte footer. `kd/e.b` (`0x2f0dd0`) and
  11.0.6.9 `z60/g.c` (`0x26f9ac`) write a 31-byte best-moment suffix.
  **Library observation** The reader can locate a pairing footer before this
  suffix. **Gallery observation (L2-Gallery)** 11.0.6.9 `a80/c.a`
  (`0x10f6a8`) writes the JPEG directory and `VCamera` fields.
  `z60/n.c` (`0x2737c8`) gives movie streams priority for duplicate keys.
  **Fixture observation (L3-Fixture)** The S60 sample uses media kit
  `1.0.0.7` and footer version `2202`. The Gallery JPEG writer uses
  `1.0.0.9`. This difference gives no device acceptance result.
- **Xiaomi vendor behavior (L1-SDK)** The writer sets MicroVideo fields and
  appends the movie. The removal operation clears one family of fields.
  **Gallery observation (L2-Gallery)** 4.3.1.15-global
  `XmpHelper.readMicroMotionVideoOffset` (`0x327508`) reads
  MicroVideo or an Android version-1 directory. Its separate
  `isGoogleMotionPhoto` probe (`0x327034`) requires a nonnegative
  integer timestamp. In 5.4.3.12-1116-global, the native `xmp_helper`
  JPEG path for secret motion photos requires `MotionPhoto=1`,
  `MotionPhotoVersion=1`, a valid
  length and a nonempty MIME value. The Dart `XmpHelper` contains a
  MicroVideo branch. Its use by the native import path is UNKNOWN.
  **Inference** Use the standard Android JPEG directory for this target.
- **Honor vendor behavior (L1-SDK)** The reader supports a 60-byte versioned
  trailer. Each of its three fields
  is 20 bytes. The versioned length is the movie length plus 20.
  A second reading path uses the Android directory. The writer can update an
  existing MPF primary image size. **Observation** The library checks JPEG and movie
  boundaries before it reads a legacy trailer. It keeps the raw timing fields
  as trailer bytes. Conversion requires an explicit sidecar or drop policy.
- **Huawei vendor behavior (L1-SDK)** The fallback reader uses the trailing
  20-byte `LIVE_` field.
  The legacy layout places two 20-byte fields after the movie.
  The decimal field gives the movie length. The wrapper delegates its other
  byte and frame queries to CameraKit.
  That runtime contract is UNKNOWN.
- **Meizu vendor behavior (L1-SDK)** The reader accepts an Android directory,
  MicroVideo, or
  `LivePhoto="originTime_length"` in `http://com.meizu.media/camera/2.0`.
  The legacy parser uses the movie length and the cover time in milliseconds.
  The writer declares eight bytes of primary padding. Its copy path appends
  the movie directly.
  **Observation** The library uses the measured JPEG boundary when those
  bytes are absent. It removes stale Meizu cover, crop and related fields
  when the caller supplies a replacement movie.
- **ZTE vendor behavior (L1-SDK)** The reader uses
  `Semantic=MotionPhoto`, length and MIME from the Android directory.
  The writer removes the old MicroVideo fields and sets the Android motion
  flag, version and timestamp. It writes the JPEG sections and copies the movie.
  **Inference** The standard JPEG writer meets this container path.

## Vendor conformance tests

The [contract schema](evidence/contracts/schema.json) defines the fields for
the [eight vendor contracts](evidence/contracts/vendors). Each byte predicate
and algebraic invariant must have a test with the same clause ID.
`cargo test -p liblivephoto --features experimental-vendors --test vendor_conformance`
also runs the experimental profile tests.

**Fixture observation (L3-Fixture)** The tests include seven OPlus JPEGs (five
public and two local-only), six Xiaomi JPEGs (one public and five local-only),
two public vivo motion JPEGs and two local-only vivo JPEGs with appended HEIF
images. Four distinct public Samsung SEF files serve as recognition controls.
The Xiaomi to OPlus to vivo test compares GainMap bytes, MPF ranges, movie
payloads and cover time. A second vivo write produces identical bytes.

The tests cite 21 unique original digests. Twelve are public.
`fixtures/manifest.json` lists 14 public rows for them, because two rows are
duplicate path aliases, and `python3 scripts/fixtures.py --fetch` downloads and
verifies each public file. The other nine are local-only samples that are not
published. The manifest marks every public row with `public: true` and lists the
nine local-only rows in the separate `local_only_fixtures` section with
`public: false` and path `extra/<sha256>.jpg`. Full verification needs a tree
with all 21 digests.

The fixture tests enforce three strictness tiers. **Full** applies when
`LIBLIVEPHOTO_FIXTURE_ROOT` is set: every declared digest is required, and a
missing file stops the test run. **Public** applies when `CI=true` or
`LIBLIVEPHOTO_FIXTURE_STRICT=1` is set and the root is not set: every public
digest is required, and a missing local-only digest prints one
`Local-only fixture not supplied` line and does not print `Unavailable fixture`.
**Lenient** applies when none of these settings is present: an absent file is
skipped with an `Unavailable fixture` line. A strict run prints the coverage,
for example `fixtures: checked=12 public=12 local_only=0 skipped=9` in the
public tier and `fixtures: checked=21 public=12 local_only=9 skipped=0` in the
full tier. Each loaded file must match its recorded SHA-256 digest. CI runs the
public tier after it fetches the public corpus, so a missing or modified public
fixture turns CI red. CI does not enforce the nine local-only digests.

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
