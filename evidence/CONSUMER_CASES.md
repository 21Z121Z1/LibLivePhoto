# Consumer experiments

Every standard CLI conversion writes `consumer-case.json`. The record binds the
library version, writer target/options, source digests and output digests. All
observations start as `not_run`. Case creation does not access a device or a gallery.

Start with these two flows:

| Flow | Input and output | Consumer checks |
| --- | --- | --- |
| Android JPEG/HEIF to Apple pair | Original Motion Photo, generated still and MOV, exact pairing/time report | Apple Photos recognition, selected video, playback/audio, cover selection, edit/save, exported resources |
| Apple pair to Android JPEG/HEIF | Original paired resources, generated Motion Photo, explicit quantization if required | Google Photos or Samsung Gallery recognition, playback/audio, cover selection, edit/save, exported resources |

Record the actual device model, OS, gallery name/version, test time and import
method. Record the camera version when available. For each check, set `pass`,
`fail`, `not_applicable` or leave `not_run`; provide a note. A pass/fail observation
must reference a hashed screenshot, log or exported file in the `evidence` array.
Use `not_applicable` with a reason for HDR or portrait features absent from the
source. Passing recognition does not imply that editing or export retains resources.

Artifact records contain a safe relative file name, decimal-string length and
SHA-256. Copy evidence into the case directory and record its digest. Then run:

```sh
liblivephoto case-check new-output/consumer-case.json
liblivephoto inspect exported-motion.jpg
liblivephoto validate exported-still.heic --movie exported-motion.mov
liblivephoto bundle-pack exported-still.heic --movie exported-motion.mov --output exported-archive
```

`case-check` verifies output/evidence file hashes and reports missing or failed
observations. It reports source hashes as registered, not reverified. It does not
contact a device, authenticate the observations or change writer support status.
Reinspect exported files and compare their resource graph, exact time, media and
auxiliary resources against the source bundle. The FFmpeg harness supplies independent
decode evidence, not HDR display or portrait-editing evidence.

The vivo example uses the same case schema and adds the exact writer-profile JSON
to the hashed outputs. Keep each device/OS/gallery/profile experiment in a separate
directory so later adjustments remain attributable.
