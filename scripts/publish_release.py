#!/usr/bin/env python3
"""Draft-only GitHub release sync and resumable, digest-verified crate publication.

This script never publishes a GitHub release and never moves or deletes a tag.
crates.io uploads require --upload-crates. Custom registries are restricted to
loopback HTTP sparse registries so real uploads only ever target crates.io.
"""
import argparse
import contextlib
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time
import tomllib
import urllib.error
import urllib.parse
import urllib.request

from package_native import source_identity
from prepare_release import (
    ROOT,
    WORKFLOWS,
    digest,
    verify_prepared_assets_local,
)

EXPECTED_REPO = '21Z121Z1/LibLivePhoto'
CRATES_IO_API = 'https://crates.io/api/v1'
PACKAGING_TOOLCHAIN = '1.90.0'  # Same toolchain as verify.yml crates job.
USER_AGENT = 'LibLivePhoto-release-verification'
DISTRIBUTION_HEADING = '## Distribution status / 分发状态'

RETRYABLE_PUBLISH_PATTERNS = (
    'no matching package named',
    'failed to select a version for',
    'failed to download from',
    'error while fetching',
    'timed out',
    'http status: 502',
    'http status: 503',
    'http status: 504',
    'http status: 429',
    'http 502',
    'http 503',
    'http 504',
    'http 429',
    '502 bad gateway',
    '503 service unavailable',
    '504 gateway',
)


class RegistryNotFound(RuntimeError):
    pass


def default_fetch(url, timeout=60):
    request = urllib.request.Request(url, headers={'User-Agent': USER_AGENT})
    try:
        with urllib.request.urlopen(request, timeout=timeout) as response:
            return response.read()
    except urllib.error.HTTPError as error:
        if error.code == 404:
            raise RegistryNotFound(url) from error
        raise RuntimeError(f'HTTP {error.code} fetching {url}') from error


def gh(*args, timeout=90, check=False):
    result = subprocess.run(['gh', *map(str, args)], capture_output=True, text=True, timeout=timeout)
    if check and result.returncode != 0:
        raise RuntimeError(f"gh {' '.join(map(str, args[:4]))} failed: {result.stderr[-2000:]}")
    return result


def api_json(endpoint):
    result = gh('api', endpoint, timeout=90)
    if result.returncode != 0:
        raise RuntimeError(f'GitHub API failed for {endpoint}: {result.stderr[-1000:]}')
    return json.loads(result.stdout)


def try_get(endpoint):
    result = gh('api', endpoint, timeout=90)
    if result.returncode == 0:
        return json.loads(result.stdout)
    if 'HTTP 404' in result.stderr:
        return None
    raise RuntimeError(f'cannot establish GitHub state for {endpoint}: {result.stderr[-1000:]}')


def tag_commit_sha(repo, tag):
    return api_json(f'repos/{repo}/commits/{tag}')['sha']


def releases_matching_tag(repo, tag):
    """Return releases whose tag_name is tag, including open drafts.

    GitHub exposes drafts only through the release list endpoint;
    GET /releases/tags/{tag} returns 404 until the draft is published.
    """
    releases, page = [], 1
    while True:
        payload = api_json(f'repos/{repo}/releases?per_page=100&page={page}')
        if not isinstance(payload, list):
            raise RuntimeError('unexpected GitHub release list payload')
        releases.extend(item for item in payload
                        if item.get('tag_name') == tag
                        or (item.get('draft') is True and item.get('name') == tag))
        if len(payload) < 100 or page >= 10:
            return releases
        page += 1


def release_by_tag(repo, tag):
    release = try_get(f'repos/{repo}/releases/tags/{tag}')
    if release is not None and release.get('draft') is not True:
        return release
    matches = releases_matching_tag(repo, tag)
    if len(matches) > 1:
        raise RuntimeError(f'multiple releases share tag {tag}; refusing ambiguous selection')
    if matches:
        return matches[0]
    return release


def draft_targets_commit(repo, release, sha):
    """True when a draft resolves to sha, with or without an existing git tag ref.

    A draft created for a new tag has no git tag ref until it is published;
    GitHub records the candidate in target_commitish (used by `gh release
    create --target <sha>`). Once a tag ref exists, its commit must match.
    """
    tag = release['tag_name']
    tag_ref = try_get(f'repos/{repo}/git/ref/tags/{tag}')
    if tag_ref is not None:
        try:
            resolved = tag_commit_sha(repo, tag)
        except RuntimeError as error:
            raise RuntimeError('release tag does not exist or cannot be resolved') from error
        return resolved == sha
    return release.get('target_commitish') == sha


def require_draft_release(repo, version, sha, release=None):
    tag = f'v{version}'
    release = release if release is not None else release_by_tag(repo, tag)
    if release is None or release.get('draft') is not True or release.get('tag_name') != tag:
        raise RuntimeError(f'{tag} is missing or is not an open draft; refusing to modify a published release')
    release_id = release['id']
    fresh = api_json(f'repos/{repo}/releases/{release_id}')
    if fresh.get('draft') is not True or fresh.get('tag_name') != tag:
        raise RuntimeError('release is not an open draft')
    if not draft_targets_commit(repo, fresh, sha):
        raise RuntimeError('release tag does not resolve to the candidate commit')
    return fresh


def sync_draft_release(repo, version, sha, directory, allow_create=False):
    """Create or update an open draft at sha, then download and hash-check every asset.

    Never changes draft status, never publishes, and never moves an existing tag.
    """
    if not re.fullmatch(r'[0-9a-f]{40}', sha) or not re.fullmatch(r'\d+\.\d+\.\d+', version):
        raise RuntimeError('full lowercase commit SHA and ordinary semantic version required')
    if not re.fullmatch(r'[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+', repo):
        raise RuntimeError('owner/repository required')
    directory = Path(directory)
    if api_json(f'repos/{repo}/commits/main')['sha'] != sha:
        raise RuntimeError('remote main no longer points to the candidate SHA')
    manifest = verify_prepared_assets_local(directory / 'assets', version)
    if manifest.get('implementation_sha') != sha or set(manifest.get('runs', {})) != set(WORKFLOWS):
        raise RuntimeError('prepared manifest source identity or CI run set mismatch')
    notes_path = directory / 'notes.md'
    if not notes_path.is_file():
        raise RuntimeError('prepared notes.md is missing')
    assets_dir = directory / 'assets'
    local_files = {p.name: p for p in sorted(assets_dir.iterdir(), key=lambda p: p.name)}
    tag = f'v{version}'

    release = release_by_tag(repo, tag)
    tag_ref = try_get(f'repos/{repo}/git/ref/tags/{tag}')
    if release is None:
        if not allow_create:
            raise RuntimeError(f'{tag} draft does not exist; refusing to create a release in registry-only mode')
        if tag_ref is not None and tag_commit_sha(repo, tag) != sha:
            raise RuntimeError('tag already exists at a different commit; refusing to move or adopt it')
        gh('release', 'create', tag, '--repo', repo, '--target', sha, '--title', tag,
           '--draft', '--notes-file', str(notes_path), check=True, timeout=180)
        for attempt in range(10):
            release = release_by_tag(repo, tag)
            if release is not None:
                break
            time.sleep(0.5)
        if release is None:
            raise RuntimeError('gh release create returned success but draft is not visible via API')

    release = require_draft_release(repo, version, sha, release)
    release_id = release['id']
    if api_json(f'repos/{repo}/commits/main')['sha'] != sha:
        raise RuntimeError('main moved before draft asset upload')

    gh('release', 'upload', tag, '--repo', repo, '--clobber',
       *[str(local_files[name]) for name in sorted(local_files)], check=True, timeout=900)

    require_draft_release(repo, version, sha, api_json(f'repos/{repo}/releases/{release_id}'))
    remote_assets = api_json(f'repos/{repo}/releases/{release_id}/assets?per_page=100')
    if not isinstance(remote_assets, list) or len(remote_assets) >= 100:
        raise RuntimeError('draft asset list empty or too large for complete inspection')
    names = [asset['name'] for asset in remote_assets]
    if len(names) != len(set(names)):
        raise RuntimeError('duplicate asset names on GitHub draft')
    unexpected = [asset for asset in remote_assets if asset['name'] not in local_files]
    if unexpected:
        require_draft_release(repo, version, sha, api_json(f'repos/{repo}/releases/{release_id}'))
        for asset in unexpected:
            gh('api', '-X', 'DELETE', f"repos/{repo}/releases/assets/{asset['id']}", check=True, timeout=90)

    require_draft_release(repo, version, sha, api_json(f'repos/{repo}/releases/{release_id}'))
    # Always resend tag_name explicitly: a PATCH that omits tag_name makes
    # GitHub normalize a draft release's tag_name to its untagged-<hash> slug.
    gh('api', '-X', 'PATCH', f'repos/{repo}/releases/{release_id}',
       '-f', f'tag_name={tag}', '-F', f'body=@{notes_path}', check=True, timeout=120)

    with tempfile.TemporaryDirectory(prefix='llp-draft-verify-') as tmp:
        gh('release', 'download', tag, '--repo', repo, '--dir', tmp, check=True, timeout=900)
        downloaded = {p.name: p for p in Path(tmp).iterdir() if p.is_file()}
        if set(downloaded) != set(local_files):
            raise RuntimeError('uploaded draft asset inventory mismatch after download')
        for name, local in local_files.items():
            if digest(downloaded[name]) != digest(local):
                raise RuntimeError('uploaded draft asset hash mismatch after download: ' + name)

    release = require_draft_release(repo, version, sha, api_json(f'repos/{repo}/releases/{release_id}'))
    if api_json(f'repos/{repo}/commits/main')['sha'] != sha:
        raise RuntimeError('main moved during draft verification')
    receipt = {
        'version': version,
        'implementation_sha': sha,
        'release_id': release_id,
        'html_url': release.get('html_url'),
        'draft': True,
        'published': False,
        'asset_count': len(local_files),
        'assets_sha256': {name: digest(path) for name, path in local_files.items()},
        'verification': 'downloaded from draft and compared byte-for-byte by SHA-256',
    }
    (directory / 'draft-verification.json').write_text(json.dumps(receipt, indent=2) + '\n')
    return receipt


def validate_candidate(identity, manifest, repo, sha, ref, version, expected_repo=EXPECTED_REPO):
    if repo != expected_repo or ref != 'refs/heads/main':
        raise RuntimeError('publication is restricted to the LibLivePhoto main branch')
    for candidate in (identity, manifest):
        if candidate.get('version') != version or candidate.get('implementation_sha') != sha:
            raise RuntimeError('publication source/version does not match the prepared candidate')
    if identity.get('working_tree_clean') is not True:
        raise RuntimeError('publication requires a clean source checkout')


def workspace_crates(root=ROOT):
    """Return publishable workspace crates in deterministic dependency order."""
    root = Path(root)
    workspace = tomllib.loads((root / 'Cargo.toml').read_text())['workspace']
    entries = {}
    for member in workspace['members']:
        manifest_path = root / member / 'Cargo.toml'
        data = tomllib.loads(manifest_path.read_text())
        package = data.get('package')
        if not package or package.get('publish') is False:
            continue
        internal_deps = set()
        sections = [data.get('dependencies', {}), data.get('build-dependencies', {})]
        for table in data.get('target', {}).values():
            sections.extend([table.get('dependencies', {}), table.get('build-dependencies', {})])
        entries[package['name']] = {'name': package['name'], 'version': package['version'],
                                    'manifest': manifest_path, 'raw_deps': sections, 'deps': set()}
    for item in entries.values():
        for section in item['raw_deps']:
            for key, spec in section.items():
                dep_name = spec.get('package', key) if isinstance(spec, dict) else key
                if dep_name in entries and dep_name != item['name']:
                    item['deps'].add(dep_name)
    remaining = {name: set(item['deps']) for name, item in entries.items()}
    ordered = []
    while remaining:
        ready = sorted(name for name, deps in remaining.items() if not deps)
        if not ready:
            raise RuntimeError('cyclic internal dependency graph among publishable crates')
        for name in ready:
            ordered.append(entries[name])
            del remaining[name]
        for deps in remaining.values():
            deps.difference_update(ready)
    return ordered


def registry_crate_state(name, version, expected_sha256, api_base=CRATES_IO_API, fetch=default_fetch):
    base = api_base.rstrip('/')
    try:
        payload = json.loads(fetch(f'{base}/crates/{name}/{version}'))
    except RegistryNotFound:
        return None
    entry = payload.get('version', {})
    archive = fetch(f'{base}/crates/{name}/{version}/download')
    archive_sha = hashlib.sha256(archive).hexdigest()
    yanked = bool(entry.get('yanked', False))
    checksum = entry.get('checksum')
    matches = (not yanked and entry.get('num') == version
               and checksum == expected_sha256 and archive_sha == expected_sha256)
    return {'num': entry.get('num'), 'yanked': yanked, 'checksum': checksum,
            'archive_sha256': archive_sha, 'matches': matches}


LOOPBACK_REGISTRY_NAME = 'llp-local-registry'


def _write_private_file(path, text):
    path.write_text(text)
    try:
        path.chmod(0o600)
    except OSError:
        pass


def _cargo_env(cargo_home, token=None, registry_index=None):
    cargo_home = Path(cargo_home)
    cargo_home.mkdir(parents=True, exist_ok=True)
    env = {**os.environ, 'CARGO_HOME': str(cargo_home)}
    credentials = cargo_home / 'credentials.toml'
    if registry_index:
        local_token = token or 'llp-loopback-token'
        _write_private_file(credentials,
                            f'[registries.{LOOPBACK_REGISTRY_NAME}]\ntoken = "{local_token}"\n')
        config = (
            f'[registries.{LOOPBACK_REGISTRY_NAME}]\nindex = "{registry_index}"\n\n'
            f'[source.crates-io]\nreplace-with = "llp-loopback-source"\n\n'
            f'[source.llp-loopback-source]\nregistry = "{registry_index}"\n'
        )
        (cargo_home / 'config.toml').write_text(config)
        env['CARGO_REGISTRIES_' + LOOPBACK_REGISTRY_NAME.upper().replace('-', '_') + '_TOKEN'] = local_token
        return env

    effective_token = token or os.environ.get('CARGO_REGISTRY_TOKEN')
    if effective_token:
        _write_private_file(credentials, f'[registries.crates-io]\ntoken = "{effective_token}"\n')
        env['CARGO_REGISTRY_TOKEN'] = effective_token
    else:
        # Allow a maintainer's existing `cargo login` session inside the isolated CARGO_HOME.
        home_credentials = Path(os.environ.get('HOME', str(Path.home()))) / '.cargo/credentials.toml'
        if home_credentials.is_file():
            _write_private_file(credentials, home_credentials.read_text())
    return env


def package_workspace_hashes(version, crates, toolchain=PACKAGING_TOOLCHAIN,
                             runner=subprocess.run, root=ROOT, target_dir=None):
    """Package the full workspace with `cargo publish --workspace --dry-run` and hash the archives.

    The archive bytes contain source files and normalized manifests only, so reusing a
    persistent target directory affects speed only, never the resulting .crate hashes.
    """
    with tempfile.TemporaryDirectory(prefix='llp-publish-cargo-home-') as cargo_tmp:
        cargo_home = Path(cargo_tmp) / 'cargo-home'
        temp_ctx = (contextlib.nullcontext(str(target_dir)) if target_dir is not None
                    else tempfile.TemporaryDirectory(prefix='llp-publish-target-'))
        with temp_ctx as tmp_target:
            resolved_target = Path(tmp_target)
            env = _cargo_env(cargo_home)
            env.pop('CARGO_REGISTRY_TOKEN', None)
            cmd = ['rustup', 'run', toolchain, 'cargo', 'publish', '--workspace', '--dry-run', '--locked',
                   '--target-dir', str(resolved_target)]
            result = runner(cmd, cwd=root, env=env, capture_output=True, text=True, timeout=1800)
            if result.returncode != 0:
                raise RuntimeError('preflight cargo publish --dry-run failed:\n' + (result.stderr or '')[-3000:])
            hashes = {}
            for crate in crates:
                archive = resolved_target / 'package' / f"{crate['name']}-{version}.crate"
                if not archive.is_file():
                    raise RuntimeError('preflight dry-run did not produce ' + archive.name)
                hashes[archive.name] = digest(archive)
            return hashes


def preflight_packaged_hashes(version, crates, expected_hashes, toolchain=PACKAGING_TOOLCHAIN,
                              runner=subprocess.run, root=ROOT, target_dir=None):
    """Prove local Cargo packaging reproduces CI's exact .crate bytes before any upload."""
    hashes = package_workspace_hashes(version, crates, toolchain=toolchain, runner=runner, root=root,
                                      target_dir=target_dir)
    for key, actual in hashes.items():
        if actual != expected_hashes.get(key):
            raise RuntimeError(
                f'local preflight archive {key} differs from the CI-verified archive hash; '
                'refusing to upload bytes that were not verified')
    return hashes


def is_retryable_publish_error(text):
    lowered = text.lower()
    return any(pattern in lowered for pattern in RETRYABLE_PUBLISH_PATTERNS)


def publish_crates(crates, version, expected_hashes, upload=False, api_base=CRATES_IO_API,
                   registry_index=None, toolchain=PACKAGING_TOOLCHAIN, index_timeout=300,
                   sleep=time.sleep, monotonic=time.monotonic, fetch=default_fetch,
                   runner=subprocess.run, root=ROOT, preflight_fn=None, token=None, target_dir=None):
    crates = list(crates)
    results = []
    with tempfile.TemporaryDirectory(prefix='llp-cargo-home-') as cargo_tmp:
        cargo_home = Path(cargo_tmp) / 'home'
        env = _cargo_env(cargo_home, token=token, registry_index=registry_index)

        def state_of(name):
            return registry_crate_state(name, version, expected_hashes[f'{name}-{version}.crate'],
                                        api_base=api_base, fetch=fetch)

        if upload:
            if preflight_fn is not None:
                preflight_fn(version, crates, expected_hashes)
            else:
                preflight_packaged_hashes(version, crates, expected_hashes, toolchain=toolchain,
                                          runner=runner, root=root, target_dir=target_dir)

        for crate in crates:
            name = crate['name']
            state = state_of(name)
            if state is not None:
                if not state['matches']:
                    raise RuntimeError(f'{name}@{version} exists on registry with a different checksum '
                                       'or yanked state; refusing to overwrite or continue')
                results.append({'name': name, 'version': version, 'action': 'skipped_already_present',
                                'present': True, 'checksum': state['checksum']})
                continue
            if not upload:
                results.append({'name': name, 'version': version, 'action': 'missing_dry_run',
                                'present': False, 'checksum': None})
                continue

            deadline = monotonic() + index_timeout
            publish_cmd = ['rustup', 'run', toolchain, 'cargo', 'publish', '-p', name, '--locked']
            if target_dir is not None:
                publish_cmd += ['--target-dir', str(target_dir)]
            if registry_index:
                publish_cmd += ['--registry', LOOPBACK_REGISTRY_NAME]
            attempt = 0
            while True:
                attempt += 1
                state = state_of(name)
                if state is not None:
                    if not state['matches']:
                        raise RuntimeError(f'{name}@{version} appeared on registry with unexpected checksum')
                    break
                result = runner(publish_cmd, cwd=root, env=env, capture_output=True, text=True, timeout=900)
                if result.returncode == 0:
                    break
                output_text = (result.stdout or '') + '\n' + (result.stderr or '')
                # The server may have accepted the upload before the client observed a failure.
                state = state_of(name)
                if state is not None:
                    if not state['matches']:
                        raise RuntimeError(f'{name}@{version} exists after failed publish with wrong checksum')
                    break
                if not is_retryable_publish_error(output_text) or monotonic() >= deadline:
                    raise RuntimeError(f'cargo publish failed for {name}@{version}:\n{output_text[-3000:]}')
                sleep(min(5.0, max(0.0, deadline - monotonic())))

            while True:
                state = state_of(name)
                if state is not None:
                    if not state['matches']:
                        raise RuntimeError(f'{name}@{version} registry archive checksum mismatch after publish')
                    break
                if monotonic() >= deadline:
                    raise TimeoutError(
                        f'{name}@{version} was not visible in registry with matching checksum within '
                        f'{index_timeout}s; rerunning this script is idempotent')
                sleep(min(5.0, max(0.0, deadline - monotonic())))
            results.append({'name': name, 'version': version, 'action': 'published',
                            'attempts': attempt, 'present': True, 'checksum': state['checksum']})

    present_count = sum(1 for item in results if item['present'])
    if present_count == len(crates) and crates:
        status = 'all_present'
    elif present_count == 0 and not upload:
        status = 'not_attempted'
    else:
        status = 'partial'
    return {'upload_attempted': bool(upload), 'status': status, 'crates': results}


def update_distribution_notes(text, status, summary, verification=None):
    if status == 'published_and_verified':
        count = len(summary['crates'])
        line = (f'Registry: all {count} crates verified and external Rust consumer/CLI checks passed.\n\n'
                f'注册表：全部 {count} 个 crate 已核对校验和，纯注册表 Rust 调用方与 CLI 安装验证通过。')
    elif status == 'not_attempted':
        line = ('Registry upload was not attempted (`registry-status.json` has details). Use the tested GitHub '
                'source/SDK assets or the Git tag installation.\n\n'
                '本次未尝试注册表上传（详见 `registry-status.json`）。可使用 GitHub 已测试源码/SDK 或 Git 标签安装。')
    else:
        line = ('Registry distribution is partial or verification is incomplete; see `registry-status.json` and '
                '`registry-verification.json`. Do not treat all crates as available on the registry.\n\n'
                '注册表分发为部分完成或验证未全部通过；详见 `registry-status.json` 与 `registry-verification.json`，'
                '请勿视为全部 crate 已上架。')
    actions = '\n'.join(f"- `{item['name']}`: {item['action']}" for item in summary['crates'])
    section = f'{DISTRIBUTION_HEADING}\n\n{line}\n\n{actions}\n'
    if DISTRIBUTION_HEADING in text:
        prefix = text[:text.index(DISTRIBUTION_HEADING)].rstrip()
    else:
        prefix = text.rstrip()
    return prefix + '\n\n' + section


def update_local_registry_status(directory, version, sha, status, summary, verification):
    assets = Path(directory) / 'assets'
    # verify_registry.py writes its receipt straight into assets/ before the
    # manifest knows about it. Ignore those two transient names for the
    # initial inventory check (they may be unlisted or stale); the closing
    # strict verification below runs only after they match the new manifest.
    receipt_files = ('registry-verification.json', 'registry-verification.json.sha256')
    manifest = verify_prepared_assets_local(assets, version, transient=receipt_files)
    receipt = {
        'version': version,
        'implementation_sha': sha,
        'status': status,
        'upload_attempted': summary['upload_attempted'],
        'crates': summary['crates'],
        'consumer_verification': verification,
    }
    status_path = assets / 'registry-status.json'
    status_path.write_text(json.dumps(receipt, indent=2) + '\n')
    status_digest = digest(status_path)
    (assets / 'registry-status.json.sha256').write_text(status_digest + '  registry-status.json\n')
    manifest['assets']['registry-status.json'] = status_digest
    verification_path = assets / 'registry-verification.json'
    verification_sidecar = assets / 'registry-verification.json.sha256'
    if verification is not None:
        verification_path.write_text(json.dumps(verification, indent=2) + '\n')
        verification_digest = digest(verification_path)
        verification_sidecar.write_text(verification_digest + '  registry-verification.json\n')
        manifest['assets']['registry-verification.json'] = verification_digest
    else:
        for stale in (verification_path, verification_sidecar):
            if stale.exists():
                stale.unlink()
        manifest['assets'].pop('registry-verification.json', None)
    manifest['registry'] = receipt
    manifest_path = assets / 'release-manifest.json'
    manifest_path.write_text(json.dumps(manifest, indent=2) + '\n')
    manifest_digest = digest(manifest_path)
    (assets / 'release-manifest.json.sha256').write_text(manifest_digest + '  release-manifest.json\n')
    verify_prepared_assets_local(assets, version)
    notes_path = Path(directory) / 'notes.md'
    notes_path.write_text(update_distribution_notes(notes_path.read_text(), status, summary, verification))
    return receipt


def is_loopback_url(value):
    parsed = urllib.parse.urlsplit(value)
    return parsed.scheme == 'http' and parsed.hostname in ('127.0.0.1', 'localhost')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--mode', choices=['draft', 'registry'], required=True)
    parser.add_argument('--sha', required=True)
    parser.add_argument('--version', required=True)
    parser.add_argument('--repo', default=EXPECTED_REPO)
    parser.add_argument('--directory', type=Path)
    parser.add_argument('--upload-crates', action='store_true',
                        help='actually publish missing crates to crates.io (otherwise status check only)')
    parser.add_argument('--index-timeout-seconds', type=int, default=300)
    parser.add_argument('--registry-api-base', default=CRATES_IO_API,
                        help='crates.io API base, or a loopback HTTP API base for local sparse-registry tests')
    parser.add_argument('--registry-index', default=None,
                        help='sparse index URL for a loopback local sparse-registry test only')
    args = parser.parse_args()

    directory = args.directory or (ROOT / 'dist/release' / args.version)
    local_registry = args.registry_api_base != CRATES_IO_API or args.registry_index is not None
    if local_registry:
        if not is_loopback_url(args.registry_api_base) or not args.registry_index or not is_loopback_url(
                args.registry_index.replace('sparse+', '', 1)):
            raise RuntimeError('custom registries are restricted to loopback HTTP sparse registries')

    if args.mode == 'draft':
        if local_registry or args.upload_crates:
            raise RuntimeError('--mode draft does not upload crates or use custom registries')
        receipt = sync_draft_release(args.repo, args.version, args.sha, directory, allow_create=True)
        print(json.dumps(receipt, indent=2))
        return

    if not 0 < args.index_timeout_seconds <= 3600:
        raise RuntimeError('--index-timeout-seconds must be in 1..3600')
    manifest = verify_prepared_assets_local(directory / 'assets', args.version)
    identity = source_identity()
    if local_registry:
        if identity.get('implementation_sha') != args.sha or identity.get('version') != args.version:
            raise RuntimeError('local sparse-registry verification must run at the matching clean commit/version')
        if identity.get('working_tree_clean') is not True or manifest.get('implementation_sha') != args.sha:
            raise RuntimeError('local sparse-registry verification requires clean matching sources and manifest')
    else:
        ref = os.environ.get('GITHUB_REF') or 'refs/heads/main'
        validate_candidate(identity, manifest, args.repo, args.sha, ref, args.version)
        if api_json(f'repos/{args.repo}/commits/main')['sha'] != args.sha:
            raise RuntimeError('remote main moved away from the candidate SHA')
        require_draft_release(args.repo, args.version, args.sha)

    crates = workspace_crates(ROOT)
    versions = {crate['version'] for crate in crates}
    if versions != {args.version}:
        raise RuntimeError(f'workspace crate versions {versions} do not match --version {args.version}')
    expected_hashes = {f"{crate['name']}-{args.version}.crate":
                       manifest['assets'][f"{crate['name']}-{args.version}.crate"] for crate in crates}

    summary = publish_crates(
        crates, args.version, expected_hashes, upload=args.upload_crates,
        api_base=args.registry_api_base, registry_index=args.registry_index,
        index_timeout=args.index_timeout_seconds,
        token='llp-local-loopback-token' if local_registry else None,
    )
    if not args.upload_crates:
        # Pure read-only status inspection: touches neither local assets nor GitHub.
        print(json.dumps(summary, indent=2))
        return

    verification = None
    if summary['status'] == 'all_present':
        receipt_path = Path(directory) / 'assets/registry-verification.json'
        cmd = [sys.executable, str(ROOT / 'scripts/verify_registry.py'), '--version', args.version,
               '--manifest', str(Path(directory) / 'assets/release-manifest.json'),
               '--receipt', str(receipt_path), '--api-base', args.registry_api_base]
        if args.registry_index:
            cmd += ['--registry-index', args.registry_index]
        result = subprocess.run(cmd, cwd=ROOT, capture_output=True, text=True, timeout=1800)
        if result.returncode != 0:
            raise RuntimeError('registry external consumer/CLI verification failed after upload; '
                              'draft left untouched. Re-run after diagnosing:\n' + (result.stderr or '')[-2000:])
        verification = json.loads(receipt_path.read_text())
        status = 'published_and_verified'
    else:
        status = summary['status']

    update_local_registry_status(directory, args.version, args.sha, status, summary, verification)
    if local_registry:
        print(json.dumps({'local_registry_status': status, 'summary': summary}, indent=2))
        return
    # Only an open draft at the same candidate commit may be updated. Never publish it.
    draft_receipt = sync_draft_release(args.repo, args.version, args.sha, directory, allow_create=False)
    print(json.dumps({'registry_status': status, 'draft': draft_receipt['html_url']}, indent=2))


if __name__ == '__main__':
    main()
