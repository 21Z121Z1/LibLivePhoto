#!/usr/bin/env python3
"""Independent ffprobe/ffmpeg checks; no Photos/Gallery behavior is asserted."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess

ROOT = Path(__file__).resolve().parent.parent


def run(args, **kwargs):
    return subprocess.run([str(a) for a in args], capture_output=True, text=True, check=True, **kwargs).stdout


def digest(path):
    with path.open("rb") as stream:
        value = hashlib.file_digest(stream, "sha256").hexdigest()
    return {"name": path.name, "length": str(path.stat().st_size), "sha256": value}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True, help="new evidence directory")
    parser.add_argument("--fixtures", action="store_true", help="also check all cached public originals")
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=False)
    root = args.output.resolve()
    subprocess.run(["cargo", "build", "--locked", "-p", "liblivephoto-cli"], cwd=ROOT, check=True)
    built = ROOT / "target/debug" / ("liblivephoto.exe" if os.name == "nt" else "liblivephoto")
    exe = root / ("tested-liblivephoto.exe" if os.name == "nt" else "tested-liblivephoto")
    shutil.copy2(built, exe)
    source_paths = sorted([ROOT / "Cargo.toml", ROOT / "Cargo.lock", *ROOT.glob("crates/*/Cargo.toml"), *ROOT.glob("crates/*/src/**/*.rs")])
    source_snapshot = [{"path": str(p.relative_to(ROOT)), "sha256": digest(p)["sha256"]} for p in source_paths]

    def cli(command, source, *options):
        return json.loads(run([exe, command, source, *options]))

    def probe_decode(movie):
        probe = json.loads(run(["ffprobe", "-v", "error", "-show_streams", "-show_format", "-of", "json", movie]))
        # Decode all video/audio streams to catch media errors beyond container parsing.
        run(["ffmpeg", "-v", "error", "-xerror", "-i", movie, "-map", "0:v", "-map", "0:a?", "-f", "null", "-"])
        hashes = run(["ffmpeg", "-v", "error", "-xerror", "-i", movie, "-map", "0:v:0", "-f", "framemd5", "-"])
        # Container timestamps may be rescaled; decoded primary frame content must match.
        frames = [line.split(",")[-1].strip() for line in hashes.splitlines() if line and not line.startswith("#")]
        if not frames:
            raise AssertionError("no primary video frame decoded")
        audio = None
        if any(s.get("codec_type") == "audio" for s in probe["streams"]):
            audio = run(["ffmpeg", "-v", "error", "-xerror", "-i", movie, "-map", "0:a:0", "-c:a", "pcm_s16le", "-f", "hash", "-hash", "sha256", "-"]).strip()
        return {"artifact": digest(movie), "streams": probe["streams"], "decoded_frames": len(frames), "frame_hashes": frames, "decoded_audio_sha256": audio}

    still, movie = root / "source.jpg", root / "source.mp4"
    run(["ffmpeg", "-v", "error", "-f", "lavfi", "-i", "testsrc2=size=160x120:rate=30", "-frames:v", "1", still])
    run(["ffmpeg", "-v", "error", "-f", "lavfi", "-i", "testsrc2=size=160x120:rate=30", "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000", "-t", "2", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", "-ac", "2", "-movflags", "+faststart", movie])
    parts = ["--parts", "--movie", movie, "--time", "1/3"]
    media = cli("inspect", still, *parts)["android_media"]
    assert media["state"] == "satisfied", media
    exact = cli("plan", still, *parts, "--target", "android-jpeg")
    assert not exact["can_execute"]
    assert any(b["code"] == "time_not_representable" for b in exact["compatibility"]["blocker_details"])
    apple = root / "apple"
    cli("convert", still, *parts, "--target", "apple", "--pair-id", "INDEPENDENT-DECODE", "--output", apple, "--unmapped", "sidecars")
    android = root / "android"
    conversion = cli("convert", apple / "resource-0.jpg", "--movie", apple / "resource-1.mov", "--target", "android-jpeg", "--max-time-error-ns", "334", "--media-policy", "require", "--output", android, "--unmapped", "sidecars")
    assert conversion["conversion"]["time"]["written"] == {"value": "333333", "timescale": 1000000}
    cli("extract-range", android / "resource-0.jpg", "--output", root / "extracted")
    baseline = probe_decode(movie)
    results = []
    for file in [apple / "resource-1.mov", root / "extracted/motion.mov"]:
        result = probe_decode(file)
        assert result["frame_hashes"] == baseline["frame_hashes"], file
        assert result["decoded_audio_sha256"] == baseline["decoded_audio_sha256"], file
        results.append(result)
    # AAC 5.1 is valid decodable media but outside the Motion Photo mono/stereo contract.
    surround = root / "surround.mp4"
    run(["ffmpeg", "-v", "error", "-i", movie, "-c:v", "copy", "-c:a", "aac", "-ac", "6", surround])
    rejected = cli("plan", still, "--parts", "--movie", surround, "--time", "1/2", "--target", "android-jpeg", "--media-policy", "reject")
    assert not rejected["can_execute"] and rejected["compatibility"]["media"]["state"] == "unsupported"
    fixtures = []
    if args.fixtures:
        rows = json.loads((ROOT / "fixtures/manifest.json").read_text())["fixtures"]
        for i, row in enumerate(rows):
            source = ROOT / "fixtures/cache" / row["path"]
            folder = root / f"fixture-{i}"
            extracted = folder / "source"
            folder.mkdir()
            info = cli("inspect", source)
            cli("extract", source, "--output", extracted)
            suffix = "mov" if info["asset"]["motion"]["mime"] == "video/quicktime" else "mp4"
            original = probe_decode(extracted / f"resource-1.{suffix}")
            target = "android-jpeg" if info["asset"]["still"]["mime"] == "image/jpeg" else "android-heif"
            extension = "jpg" if target == "android-jpeg" else "heic"
            cli("convert", source, "--target", target, "--unmapped", "sidecars", "--output", folder / "android")
            cli("extract-range", folder / "android" / f"resource-0.{extension}", "--output", folder / "motion")
            converted = probe_decode(folder / "motion" / f"motion.{suffix}")
            assert converted["artifact"]["sha256"] == original["artifact"]["sha256"]
            assert converted["frame_hashes"] == original["frame_hashes"]
            fixture = {"path": row["path"], "source": digest(source), "original_movie": original, "android_movie": converted}
            if info["asset"]["presentation"] is not None:
                cli("convert", source, "--target", "apple", "--pair-id", f"FIXTURE-{i}", "--unmapped", "sidecars", "--output", folder / "apple")
                pair = probe_decode(folder / "apple/resource-1.mov")
                assert pair["frame_hashes"] == original["frame_hashes"], row["path"]
                assert pair["decoded_audio_sha256"] == original["decoded_audio_sha256"], row["path"]
                fixture["apple_movie"] = pair
            fixtures.append(fixture)
            print(f"independent decode passed: {row['path']}", flush=True)
    if any(digest(ROOT / item["path"])["sha256"] != item["sha256"] for item in source_snapshot):
        raise AssertionError("source files changed during independent validation")
    report = {"schema_version": 1, "ffmpeg": run(["ffmpeg", "-version"]).splitlines()[0],
              "ffprobe": run(["ffprobe", "-version"]).splitlines()[0], "cli": run([exe, "--version"]).strip(),
              "cli_binary": digest(exe), "source_git_head": run(["git", "rev-parse", "HEAD"], cwd=ROOT).strip(),
              "source_files": source_snapshot,
              "decode_scope": "all tracks in the primary motion resource; separate auxiliary resources are not decoded",
              "generated_source": baseline, "generated_outputs": results, "aac_surround_rejected": True,
              "fixtures": fixtures, "target_consumer": "unverified"}
    (root / "independent-media.json").write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps({"independent_media": "passed", "fixtures": len(fixtures), "report": str(root / "independent-media.json")}))


if __name__ == "__main__":
    main()
