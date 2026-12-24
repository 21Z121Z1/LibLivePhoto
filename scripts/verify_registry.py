#!/usr/bin/env python3
"""Install the actual crates.io release into an empty Cargo home and exercise it."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import tomllib
import urllib.request

from prepare_release import workspace_manifests

ROOT = Path(__file__).resolve().parents[1]
SOURCE = (ROOT / "tools/xtask/probes/external_consumer.rs").read_text(encoding="utf-8")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--version', required=True)
    parser.add_argument('--manifest', type=Path, required=True)
    parser.add_argument('--receipt', type=Path, required=True)
    parser.add_argument('--api-base', default='https://crates.io/api/v1')
    parser.add_argument('--registry-index', default=None,
                        help='sparse index URL for a loopback local registry test (replaces crates-io source)')
    args = parser.parse_args()
    api_base = args.api_base.rstrip('/')
    local_registry = args.registry_index is not None
    if local_registry:
        for value in (api_base, args.registry_index.replace('sparse+', '', 1)):
            if not value.startswith('http://127.0.0.1:') and not value.startswith('http://localhost:'):
                raise RuntimeError('custom registry index/API must be loopback HTTP')
    if not re.fullmatch(r'\d+\.\d+\.\d+', args.version):
        raise RuntimeError('ordinary semantic version required')
    release = json.loads(args.manifest.read_text())
    if release['version'] != args.version:
        raise RuntimeError('release manifest version mismatch')
    expected_crates = {tomllib.loads(p.read_text())['package']['name'] for p in workspace_manifests()
                       if tomllib.loads(p.read_text())['package'].get('publish') is not False}
    checksums = {}
    for name, expected in release['assets'].items():
        suffix = f'-{args.version}.crate'
        if not name.endswith(suffix):
            continue
        crate = name[:-len(suffix)]
        request = urllib.request.Request(f'{api_base}/crates/{crate}/{args.version}',
                                         headers={'User-Agent': 'LibLivePhoto-release-verification'})
        with urllib.request.urlopen(request, timeout=60) as response:
            uploaded = json.load(response)['version']
        if uploaded['num'] != args.version or uploaded['yanked'] or uploaded['checksum'] != expected:
            raise RuntimeError('registry version/checksum does not match tested archive: ' + crate)
        checksums[crate] = uploaded['checksum']
    if set(checksums) != expected_crates:
        raise RuntimeError('published registry crate set does not match the workspace: ' + str(checksums.keys()))
    with tempfile.TemporaryDirectory(prefix='liblivephoto-registry-') as tmp:
        directory = Path(tmp)
        cargo_home = directory / 'cargo'
        cargo_home.mkdir(parents=True)
        if local_registry:
            (cargo_home / 'config.toml').write_text(
                '[source.crates-io]\nreplace-with = "llp-verify-loopback"\n'
                '[source.llp-verify-loopback]\nregistry = "' + args.registry_index + '"\n')
        env = {**os.environ, 'CARGO_HOME': str(cargo_home)}
        # Verification needs no registry credential and never reads a local patch config.
        env.pop('CARGO_REGISTRY_TOKEN', None)
        consumer = directory / 'consumer'
        (consumer / 'src').mkdir(parents=True)
        (consumer / 'Cargo.toml').write_text(
            '[package]\nname="registry-consumer"\nversion="0.0.0"\nedition="2021"\n'
            '[workspace]\n[dependencies]\nliblivephoto="=' + args.version + '"\n')
        (consumer / 'src/main.rs').write_text(SOURCE)

        def run(command, **kwargs):
            return subprocess.run(list(map(str, command)), cwd=consumer, env=env, check=True,
                                  text=True, timeout=1200, **kwargs)

        run(['cargo', 'run', '--quiet', '--', ROOT / 'web/public/demo/motion-photo.jpg',
             ROOT / 'fixtures/syntax/aac-direct.mp4', ROOT / 'fixtures/syntax/aac-pce-wave.mov'])
        metadata = json.loads(run(['cargo', 'metadata', '--format-version', '1'], capture_output=True).stdout)
        for package in metadata['packages']:
            if package['name'].startswith('liblivephoto'):
                source = package['source'] or ''
                if package['version'] != args.version:
                    raise RuntimeError('consumer resolved a wrong LibLivePhoto dependency version')
                if local_registry:
                    # Cargo keeps the canonical crates.io source ID under source replacement;
                    # test_local_sparse_publish.py additionally proves from the local HTTP
                    # server log that all liblivephoto index/.crate downloads hit loopback only.
                    allowed_sources = {args.registry_index}
                    if source.startswith('sparse+'):
                        allowed_sources.add('sparse+' + args.registry_index)
                    allowed_sources.add('registry+https://github.com/rust-lang/crates.io-index')
                    if not (source.startswith('registry+') or source.startswith('sparse+')) or source not in allowed_sources:
                        raise RuntimeError('consumer resolved LibLivePhoto from non-registry or unexpected source: ' + source)
                elif source != 'registry+https://github.com/rust-lang/crates.io-index':
                    raise RuntimeError('consumer resolved a non-crates.io LibLivePhoto dependency: ' + source)
        run(['cargo', 'install', '--locked', '--version', args.version, '--root', directory / 'installed',
             'liblivephoto-cli'])
        cli = directory / 'installed/bin/llp'
        version = json.loads(run([cli, 'version'], capture_output=True).stdout)
        if (not version['success'] or version['metadata']['version'] != args.version or
                version['metadata']['protocol'] != 'LLP1'):
            raise RuntimeError('installed registry CLI returned an unexpected version')
        sample = ROOT / 'web/public/demo/motion-photo.jpg'
        for operation in ('parse', 'check'):
            result = json.loads(run([cli, operation, sample], capture_output=True).stdout)
            if not result['success']:
                raise RuntimeError('installed registry CLI failed: ' + operation)
        output = directory / 'extracted'
        run([cli, 'extract', sample, '--video', '--out', output])
        if (output / 'resource-1.mp4').read_bytes() != (ROOT / 'web/public/demo/motion.mp4').read_bytes():
            raise RuntimeError('registry CLI extraction changed the video bytes')
    receipt = {'version': args.version, 'implementation_sha': release['implementation_sha'],
               'status': 'published_and_verified', 'registry_checksums': checksums,
               'external_rust_consumer': 'passed', 'installed_cli': 'passed',
               'api_base': api_base,
               'dependency_resolution': (
                   'loopback sparse registry only (crates-io source replacement), empty Cargo home, no path/patch dependencies'
                   if local_registry else
                   'crates.io only, empty Cargo home, no path/patch dependencies')}
    args.receipt.parent.mkdir(parents=True, exist_ok=True)
    args.receipt.write_text(json.dumps(receipt, indent=2) + '\n')
    print(json.dumps(receipt, indent=2))


if __name__ == '__main__':
    main()
