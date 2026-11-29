#!/usr/bin/env python3
"""Compare peak RSS of bounded index and complete inspect on the same standard file."""
import argparse
import hashlib
import json
import platform
from pathlib import Path
import re
import subprocess


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("input", type=Path)
    parser.add_argument("--executable", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    system = platform.system()
    if system not in ("Darwin", "Linux"):
        raise SystemExit("RSS measurement requires macOS time -l or GNU time -v")
    rows = []
    for command in ("index", "inspect"):
        result = subprocess.run(["/usr/bin/time", "-l" if system == "Darwin" else "-v", str(args.executable.resolve()), command, str(args.input.resolve())], capture_output=True, text=True, check=True)
        value = json.loads(result.stdout)
        pattern = r"(\d+)\s+maximum resident set size" if system == "Darwin" else r"Maximum resident set size \(kbytes\):\s*(\d+)"
        match = re.search(pattern, result.stderr)
        if not match:
            raise RuntimeError(result.stderr)
        rows.append({"command": command, "peak_rss_bytes": str(int(match.group(1)) * (1 if system == "Darwin" else 1024)),
                     "scope": value.get("index", {}).get("validation_scope", "full_resource_and_track_parse"), "time_output": result.stderr})
    with args.input.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    report = {"schema_version": 1, "platform": platform.platform(), "input": str(args.input), "input_bytes": str(args.input.stat().st_size),
              "input_sha256": digest, "measurements": rows, "note": "Different validation scopes; one run each, no general speed claim."}
    with args.output.open("x") as stream:
        json.dump(report, stream, indent=2)
        stream.write("\n")
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
