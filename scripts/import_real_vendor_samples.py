#!/usr/bin/env python3
import argparse
import hashlib
import json
from pathlib import Path
import tempfile


ROOT = Path(__file__).resolve().parents[1]
DESTINATION = ROOT / "fixtures/real-samples"


def checked_relative_path(value):
    path = Path(value)
    if path.is_absolute() or not path.parts or ".." in path.parts:
        raise ValueError(f"Expected a path below the fixture directory: {value}")
    return path


def verify(path, data, sample):
    if len(data) != sample["bytes"] or hashlib.sha256(data).hexdigest() != sample["sha256"]:
        raise ValueError(f"{path} does not match the real sample manifest")


def main():
    parser = argparse.ArgumentParser(description="Copy XDRemux test media into an ignored local fixture directory")
    parser.add_argument("source", type=Path, help="XDRemux fixtures directory")
    source = parser.parse_args().source.resolve(strict=True)
    manifest = json.loads((DESTINATION / "manifest.json").read_text(encoding="utf-8"))
    copied = 0
    for sample in manifest["samples"]:
        origin = source / checked_relative_path(sample["sourcePath"])
        destination = DESTINATION / checked_relative_path(sample["relativePath"])
        data = origin.read_bytes()
        verify(origin, data, sample)
        if destination.exists():
            verify(destination, destination.read_bytes(), sample)
            continue
        destination.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=destination.parent) as scratch:
            pending = Path(scratch) / destination.name
            pending.write_bytes(data)
            destination.hardlink_to(pending)
        copied += 1
    print(f"Verified {len(manifest['samples'])} real vendor samples, {copied} copied")


if __name__ == "__main__":
    main()
