#!/usr/bin/env python3
"""Exercise the installable Python adapter from an independent temporary project."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parent.parent
SOURCE = r'''
from pathlib import Path
import hashlib, json, sys
from liblivephoto_bridge import Client, LibLivePhotoError

base=Path(sys.argv[2]); client=Client(sys.argv[1]); source=Path(sys.argv[3])
before=hashlib.sha256(source.read_bytes()).hexdigest()
info=client.inspect(source)
assert info["schema_version"]==1 and info["target_consumer"]=="unverified"
assert isinstance(info["asset"]["motion"]["extents"][0]["lower_bound"],str)
blocked=client.plan(source,"apple")
assert not blocked["can_execute"] and any(b["code"]=="missing_pairing" for b in blocked["compatibility"]["blocker_details"])
try: client.convert(source,"apple",base/"blocked")
except LibLivePhotoError as e: assert e.code=="conversion_blocked" and "preflight" in e.report
else: raise AssertionError("blocked conversion succeeded")
assert not (base/"blocked").exists()
apple=base/"apple with spaces"; android=base/"android"; extraction=base/"extracted"
client.convert(source,"apple",apple,pair_id="PYTHON-CONSUMER",unmapped="sidecars")
client.validate(apple/"resource-0.jpg",movie=apple/"resource-1.mov")
client.convert(apple/"resource-0.jpg","android-jpeg",android,movie=apple/"resource-1.mov",unmapped="sidecars")
client.extract(android/"resource-0.jpg",extraction)
assert (extraction/"resource-1.mov").read_bytes()==(apple/"resource-1.mov").read_bytes()
case=client.run("case-check",android/"consumer-case.json")
assert not case["review"]["complete"] and case["output_and_evidence_hashes_match"]
try: client.convert(source,"android-jpeg",android,unmapped="sidecars")
except LibLivePhotoError as e: assert e.code=="io_error"
else: raise AssertionError("existing directory overwritten")
bundle=base/"bundle"; restored=base/"restored"
client.run("bundle-pack",source,output=bundle)
client.run("bundle-restore",bundle/"manifest.json",output=restored)
assert (restored/"source-0.jpg").read_bytes()==source.read_bytes()
client.run("bundle-convert",bundle/"manifest.json",target="apple",output=base/"reimported",pair_id="BUNDLE",unmapped="sidecars")
index=client.run("index",android/"resource-0.jpg")["index"]
assert index["validation_scope"]=="directory_and_container_headers"
client.run("extract-range",android/"resource-0.jpg",output=base/"range")
assert (base/"range/motion.mov").read_bytes()==(apple/"resource-1.mov").read_bytes()
assert hashlib.sha256(source.read_bytes()).hexdigest()==before
print(json.dumps({"python_consumer":"passed","schema_version":1,"target_consumer":"unverified"}))
'''


def main():
    subprocess.run(["cargo", "build", "--locked", "-p", "liblivephoto-cli"], cwd=ROOT, check=True)
    exe = ROOT / "target/debug" / ("liblivephoto.exe" if os.name == "nt" else "liblivephoto")
    with tempfile.TemporaryDirectory(prefix="liblivephoto-python-") as tmp:
        base = Path(tmp)
        package = base / "installed"
        subprocess.run([sys.executable, "-m", "pip", "install", "--no-cache-dir", "--no-deps", "--target", str(package), str(ROOT / "bindings/python")], check=True)
        (base / "consumer.py").write_text(SOURCE, encoding="utf-8")
        seeds = base / "seeds"
        subprocess.run(["cargo", "run", "--locked", "--quiet", "-p", "liblivephoto", "--example", "fuzz_seeds", "--", str(seeds)], cwd=ROOT, check=True)
        env = dict(os.environ, PYTHONPATH=str(package))
        subprocess.run([sys.executable, str(base / "consumer.py"), str(exe), str(base), str(seeds / "asset_input/single-track")], cwd=base, env=env, check=True)


if __name__ == "__main__":
    main()
