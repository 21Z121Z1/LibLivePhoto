#!/usr/bin/env python3
"""Compatibility entry point printed by older workspace fixture tests."""
from pathlib import Path
import subprocess
import sys

if __name__ == "__main__":
    manifest = Path(__file__).resolve().parents[1] / "tools/xtask/Cargo.toml"
    raise SystemExit(subprocess.call([
        "cargo", "run", "--locked", "--manifest-path", str(manifest), "--", "fixtures", *sys.argv[1:],
    ]))
