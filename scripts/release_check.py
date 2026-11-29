#!/usr/bin/env python3
"""Build/test unpacked crate archives and install their CLI without publishing."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile

ROOT = Path(__file__).resolve().parent.parent


def run(command, *, cwd=ROOT):
    subprocess.run([str(a) for a in command], cwd=cwd, check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True, help="new output directory")
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=False)
    output = args.output.resolve()
    # Cargo 1.96 Homebrew's workspace verifier can fail in its temporary registry
    # with 'no hash listed'. Verify the real archives below using local sibling patches.
    run(["cargo", "package", "--workspace", "--allow-dirty", "--no-verify", "--offline"])
    metadata = json.loads(subprocess.check_output(["cargo", "metadata", "--no-deps", "--format-version", "1"], cwd=ROOT))
    rows = []
    with tempfile.TemporaryDirectory(prefix="liblivephoto-release-") as temp:
        root = Path(temp)
        packages = {}
        for package in metadata["packages"]:
            name, version = package["name"], package["version"]
            archive = ROOT / "target/package" / f"{name}-{version}.crate"
            shutil.copyfile(archive, output / archive.name)
            with tarfile.open(archive) as tar:
                for member in tar.getmembers():
                    path = Path(member.name)
                    if path.is_absolute() or ".." in path.parts or member.issym() or member.islnk():
                        raise ValueError("unsafe crate archive member")
                tar.extractall(root, filter="data")
            packages[name] = root / f"{name}-{version}"
            rows.append({"name": archive.name, "sha256": hashlib.sha256(archive.read_bytes()).hexdigest()})
        config = root / "patches.toml"
        config.write_text("[patch.crates-io]\n" + "\n".join(f'{name} = {{ path = {json.dumps(str(path))} }}' for name, path in packages.items()) + "\n")
        target = ROOT / "target/release-check"
        for name in ["liblivephoto-format", "liblivephoto", "liblivephoto-cli"]:
            run(["cargo", "test", "--offline", "--all-targets", "--all-features", "--config", config,
                 "--manifest-path", packages[name] / "Cargo.toml", "--target-dir", target], cwd=root)
        run(["cargo", "install", "--offline", "--config", config, "--path", packages["liblivephoto-cli"],
             "--root", output / "installed", "--target-dir", target], cwd=root)
        exe = output / "installed/bin" / ("liblivephoto.exe" if os.name == "nt" else "liblivephoto")
        seeds = root / "seeds"
        run(["cargo", "run", "--offline", "--quiet", "-p", "liblivephoto", "--example", "fuzz_seeds", "--", seeds])
        source = seeds / "asset_input/single-track"
        run([exe, "convert", source, "--target", "apple", "--pair-id", "ARCHIVE-CONSUMER", "--unmapped", "sidecars", "--output", root / "apple"])
        run([exe, "extract", root / "apple/resource-0.jpg", "--movie", root / "apple/resource-1.mov", "--output", root / "extracted"])
        if (root / "extracted/resource-1.mov").read_bytes() != (root / "apple/resource-1.mov").read_bytes():
            raise AssertionError("archive CLI extraction differs")
        rows.append({"name": str(exe.relative_to(output)), "sha256": hashlib.sha256(exe.read_bytes()).hexdigest()})
    report = {"schema_version": 1, "archives": rows, "unpacked_tests": "passed", "installed_cli_conversion_and_extraction": "passed",
              "dependency_resolution": "local sibling crate patches; external registry dependencies from lock/cache",
              "registry_publication": "not_performed", "target_consumer": "unverified"}
    (output / "release-check.json").write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps({"release_check": "passed", "report": str(output / "release-check.json")}))


if __name__ == "__main__":
    main()
