#!/usr/bin/env python3
"""Compatibility entry point referenced by published crate documentation."""
from pathlib import Path
import subprocess
import sys

if __name__ == "__main__":
    manifest = Path(__file__).resolve().parents[1] / "tools/xtask/Cargo.toml"
    raise SystemExit(subprocess.call([
        "cargo", "run", "--locked", "--manifest-path", str(manifest), "--", "verify-crates", *sys.argv[1:],
    ]))
