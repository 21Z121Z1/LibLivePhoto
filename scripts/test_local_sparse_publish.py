#!/usr/bin/env python3
"""End-to-end loopback sparse-registry test of real Cargo packaging, upload and consumption.

Proves without mocks that:
1. `publish_crates` preflight archives (cargo publish --workspace --dry-run, Rust 1.90.0) match
   both the expected CI hashes and the exact .crate bytes actually uploaded to a registry.
2. Before publication, an isolated external consumer cannot resolve unpublished workspace crates
   from the sparse registry. After a partial failure (injected HTTP 500 on a later crate's first
   PUT), exactly the published prefix is resolvable by consumers while unpublished crates are not,
   and HTTP 500 causes an immediate non-retried abort (zero outer `publish_crates` retries).
3. A fresh second `publish_crates` invocation skips checksum-matching published crates and publishes
   only the missing ones; a third invocation is a pure no-op that issues zero upload PUTs and zero
   `cargo publish -p` subprocesses (idempotency).
4. All Cargo uploads authenticate; loopback source replacement proves no LibLivePhoto crate is ever
   fetched from upstream crates.io (any attempted upstream proxy of a local crate is recorded and
   refused); and `verify_registry.py` proves an empty-Cargo-home consumer and
   `cargo install --locked liblivephoto-cli` download and run byte-identical packages from loopback.

Only binds to 127.0.0.1 on an ephemeral port and never uploads to crates.io. Crates.io is used only
as an upstream for third-party dependencies (serde etc.) whose checksums come from crates.io's own
sparse index and are verified by Cargo itself.
"""

import argparse
import hashlib
import http.server
import io
import json
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
import tomllib
import urllib.error
import urllib.request

from publish_release import (
    PACKAGING_TOOLCHAIN,
    is_retryable_publish_error,
    package_workspace_hashes,
    publish_crates,
    workspace_crates,
)

ROOT = Path(__file__).resolve().parents[1]
UA = {'User-Agent': 'liblivephoto-local-sparse-e2e'}


def sparse_index_path(name):
    lowered = name.lower()
    length = len(lowered)
    if length == 1:
        return f'1/{lowered}'
    if length == 2:
        return f'2/{lowered}'
    if length == 3:
        return f'3/{lowered[0]}/{lowered}'
    return f'{lowered[:2]}/{lowered[2:4]}/{lowered}'


def sparse_entry(name, version, archive_bytes):
    cksum = hashlib.sha256(archive_bytes).hexdigest()
    with tarfile.open(fileobj=io.BytesIO(archive_bytes), mode='r:gz') as tar:
        member = tar.getmember(f'{name}-{version}/Cargo.toml')
        manifest = tomllib.loads(tar.extractfile(member).read().decode())
    package = manifest['package']
    deps = []

    def add_table(table, kind, target):
        for alias, spec in (table or {}).items():
            if isinstance(spec, str):
                entry = {'name': alias, 'req': spec, 'features': [], 'optional': False,
                         'default_features': True, 'target': target, 'kind': kind}
            elif isinstance(spec, dict):
                req = spec.get('version')
                if not req:
                    raise AssertionError(f'unpackaged path dependency in index entry: {alias}={spec}')
                entry = {
                    'name': alias,
                    'req': req,
                    'features': list(spec.get('features', [])),
                    'optional': bool(spec.get('optional', False)) if kind == 'normal' else False,
                    'default_features': bool(spec.get('default-features', True)),
                    'target': target,
                    'kind': kind,
                }
                if spec.get('package'):
                    entry['package'] = spec['package']
            else:
                raise AssertionError(f'bad dependency spec {spec}')
            deps.append(entry)

    add_table(manifest.get('dependencies'), 'normal', None)
    add_table(manifest.get('build-dependencies'), 'build', None)
    add_table(manifest.get('dev-dependencies'), 'dev', None)
    for cfg, table in (manifest.get('target') or {}).items():
        add_table(table.get('dependencies'), 'normal', cfg)
        add_table(table.get('build-dependencies'), 'build', cfg)
        add_table(table.get('dev-dependencies'), 'dev', cfg)

    features_all = manifest.get('features') or {}
    # Cargo merges disjoint `features` and `features2`; using `features2` for all feature
    # definitions is valid on all modern Cargo versions (>=1.60) and avoids v1 syntax filtering.
    obj = {
        'name': name,
        'vers': version,
        'deps': deps,
        'cksum': cksum,
        'features': {},
        'features2': {k: list(v) for k, v in features_all.items()},
        'yanked': False,
    }
    if package.get('rust-version'):
        obj['rust_version'] = str(package['rust-version'])
    if package.get('links'):
        obj['links'] = package['links']
    return obj


class SparseRegistryState:
    def __init__(self, local_names, work_dir, http500_crate):
        self.local_names = set(local_names)
        self.local_paths = {sparse_index_path(n): n for n in self.local_names}
        self.work_dir = Path(work_dir)
        self.cache_dir = self.work_dir / 'upstream-cache'
        self.cache_dir.mkdir(parents=True, exist_ok=True)
        self.http500_crate = http500_crate
        self.http500_injected = False
        self.archives = {}          # (name, version) -> bytes
        self.cksums = {}            # (name, version) -> sha256 hex
        self.index_lines = {}       # name -> {version: json line}
        self.lock = threading.Lock()
        self.put_events = []
        self.local_index_gets = []
        self.local_downloads = []
        self.upstream_liblivephoto_attempts = []
        self.bad_auth_puts = 0
        self.upstream_index_cache = {}
        self.expected_token = 'llp-loopback-token'
        self.port = None

    @property
    def origin(self):
        return f'http://127.0.0.1:{self.port}'

    @property
    def api_base(self):
        return f'{self.origin}/api/v1'

    @property
    def sparse_index_url(self):
        return f'sparse+{self.origin}/index/'


def make_handler(state):
    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = 'HTTP/1.1'

        def log_message(self, fmt, *args):
            pass

        def _send(self, code, body=b'', content_type='application/octet-stream'):
            if isinstance(body, str):
                body = body.encode('utf-8')
            try:
                self.send_response(code)
                self.send_header('Content-Type', content_type)
                self.send_header('Content-Length', str(len(body)))
                self.send_header('Cache-Control', 'no-store')
                self.end_headers()
                if self.command != 'HEAD':
                    self.wfile.write(body)
            except (BrokenPipeError, ConnectionResetError):
                # HTTP clients close sockets immediately on expected 404 responses.
                self.close_connection = True

        def do_GET(self):
            path = self.path.split('?', 1)[0]
            try:
                if path == '/index/config.json':
                    self._send(200, json.dumps({
                        'dl': f'{state.origin}/dl',
                        'api': state.origin,
                    }), 'application/json')
                    return
                if path.startswith('/index/'):
                    rel = path[len('/index/'):]
                    local_name = state.local_paths.get(rel)
                    if local_name is not None:
                        with state.lock:
                            state.local_index_gets.append((local_name, time.monotonic()))
                            lines = state.index_lines.get(local_name, {})
                            body = ('\n'.join(lines.values()) + '\n').encode() if lines else b''
                        if not lines:
                            self._send(404, 'not found\n', 'text/plain')
                        else:
                            self._send(200, body, 'text/plain')
                        return
                    # Third-party index path: proxy crates.io sparse index with caching.
                    body = self._proxy_upstream_index(rel)
                    if body is None:
                        self._send(404, 'not found\n', 'text/plain')
                    else:
                        self._send(200, body, 'text/plain')
                    return
                if path.startswith('/dl/'):
                    rest = path[len('/dl/'):]
                    m = re.fullmatch(r'([^/]+)/([^/]+)/download', rest)
                    if m:
                        crate, version = m.group(1), m.group(2)
                    else:
                        m = re.fullmatch(r'([^/]+)/([^/]+)/([^/]+)\.crate', rest)
                        if m and m.group(2) == m.group(1):
                            crate, version = m.group(1), m.group(3)
                        else:
                            self._send(400, 'unrecognized dl path ' + path, 'text/plain')
                            return
                    with state.lock:
                        is_local = crate.lower() in state.local_names
                        data = state.archives.get((crate, version))
                        if is_local:
                            state.local_downloads.append((crate, version, time.time()))
                    if is_local:
                        if data is None:
                            self._send(404, 'local crate version not published yet\n', 'text/plain')
                        else:
                            self._send(200, data)
                        return
                    payload = self._proxy_upstream_crate(crate, version)
                    if payload is None:
                        self._send(404, 'upstream crate not found\n', 'text/plain')
                    else:
                        self._send(200, payload)
                    return
                if path.startswith('/api/v1/crates/'):
                    md = re.fullmatch(r'/api/v1/crates/([^/]+)/([^/]+)/download', path)
                    if md:
                        crate, version = md.group(1), md.group(2)
                        with state.lock:
                            data = state.archives.get((crate, version))
                        if data is None:
                            self._send(404, '{"errors":[{"detail":"Not Found"}]}', 'application/json')
                        else:
                            self._send(200, data, 'application/octet-stream')
                        return
                    m = re.fullmatch(r'/api/v1/crates/([^/]+)/([^/]+)', path)
                    if m:
                        crate, version = m.group(1), m.group(2)
                        with state.lock:
                            cksum = state.cksums.get((crate, version))
                        if cksum is None:
                            self._send(404, '{"errors":[{"detail":"Not Found"}]}', 'application/json')
                        else:
                            self._send(200, json.dumps({
                                'crate': {'id': crate},
                                'version': {'crate': crate, 'num': version, 'yanked': False,
                                            'checksum': cksum},
                            }), 'application/json')
                            return
                self._send(404, 'not found', 'text/plain')
            except (BrokenPipeError, ConnectionResetError):
                self.close_connection = True
            except Exception as exc:  # keep server thread alive and surface error to client
                self._send(500, f'server handler exception: {exc}', 'text/plain')

        def _proxy_upstream_index(self, rel):
            local_hit = state.local_paths.get(rel)
            if local_hit is None:
                # Defensive lookup by sparse path computed from canonical local names.
                for candidate in state.local_names:
                    if sparse_index_path(candidate) == rel:
                        local_hit = candidate
                        break
            if local_hit is not None:
                with state.lock:
                    state.upstream_liblivephoto_attempts.append(('index', rel))
                return None
            with state.lock:
                if rel in state.upstream_index_cache:
                    cached = state.upstream_index_cache[rel]
                    if isinstance(cached, bytes) or cached is None:
                        return cached
            url = 'https://index.crates.io/' + rel
            result = None
            for attempt in range(4):
                try:
                    with urllib.request.urlopen(urllib.request.Request(url, headers=UA), timeout=60) as resp:
                        result = resp.read()
                    break
                except urllib.error.HTTPError as err:
                    if err.code == 404:
                        result = None
                        break
                    time.sleep(1 + attempt)
                except Exception:
                    time.sleep(1 + attempt)
            with state.lock:
                state.upstream_index_cache[rel] = result
            return result

        def _proxy_upstream_crate(self, crate, version):
            if crate.lower() in state.local_names:
                with state.lock:
                    state.upstream_liblivephoto_attempts.append(('crate', f'{crate}-{version}'))
                return None
            # Crate file names on static.crates.io use original case; crates.io paths for
            # packages published lowercase use lowercase. Try exact name then lowercase.
            for candidate in (crate, crate.lower()):
                cache_file = state.cache_dir / f'{candidate}-{version}.crate'
                if cache_file.is_file():
                    return cache_file.read_bytes()
                url = f'https://static.crates.io/crates/{candidate}/{candidate}-{version}.crate'
                for attempt in range(3):
                    try:
                        with urllib.request.urlopen(urllib.request.Request(url, headers=UA), timeout=120) as resp:
                            data = resp.read()
                        cache_file.write_bytes(data)
                        return data
                    except urllib.error.HTTPError as err:
                        if err.code == 404:
                            break
                        time.sleep(1 + attempt)
                    except Exception:
                        time.sleep(1 + attempt)
            return None

        def do_PUT(self):
            path = self.path.split('?', 1)[0]
            length = int(self.headers.get('Content-Length', '0'))
            raw = self.rfile.read(length)
            if path != '/api/v1/crates/new':
                self._send(404, 'not found', 'application/json')
                return
            auth_ok = self.headers.get('Authorization') == state.expected_token
            try:
                # Cargo/crates.io publish wire format uses little-endian u32 lengths:
                # u32le json_len | JSON | u32le crate_len | .crate (gzip) bytes.
                if len(raw) < 8:
                    raise ValueError(f'publish body too short: {len(raw)} bytes')
                json_len = struct.unpack('<I', raw[:4])[0]
                if json_len == 0 or json_len > 16 * 1024 * 1024 or 4 + json_len + 4 > len(raw):
                    raise ValueError(f'implausible json_len={json_len} for body={len(raw)} bytes')
                header = json.loads(raw[4:4 + json_len].decode('utf-8'))
                off = 4 + json_len
                crate_len = struct.unpack('<I', raw[off:off + 4])[0]
                if off + 4 + crate_len != len(raw):
                    raise ValueError(
                        f'length mismatch: crate_len={crate_len}, remaining={len(raw) - off - 4}'
                    )
                archive = raw[off + 4:off + 4 + crate_len]
                if not archive.startswith(b'\x1f\x8b'):
                    raise ValueError('crate archive is not gzip data')
                name = header['name']
                version = header['vers']
            except Exception as exc:
                diag = f'head={raw[:16].hex()} total={len(raw)}'
                self._send(400, f'bad publish framing: {exc} ({diag})', 'application/json')
                return
            with state.lock:
                state.put_events.append({'name': name, 'version': version, 'auth_ok': auth_ok,
                                         'monotonic': time.monotonic()})
                if not auth_ok:
                    state.bad_auth_puts += 1
                    self._send(403, '{"errors":[{"detail":"missing or invalid authorization token"}]}',
                               'application/json')
                    return
                if (name, version) in state.archives:
                    self._send(400, '{"errors":[{"detail":"crate version already exists on registry"}]}',
                               'application/json')
                    return
                if name == state.http500_crate and not state.http500_injected:
                    state.http500_injected = True
                    state.put_events[-1]['result'] = 'injected_http_500'
                    self._send(500, '{"errors":[{"detail":"synthetic upload interruption for recovery testing"}]}',
                               'application/json')
                    return
            # Parse and build sparse index outside lock to keep handler simple.
            line_obj = sparse_entry(name, version, archive)
            line = json.dumps(line_obj, separators=(',', ':'))
            cksum = line_obj['cksum']
            with state.lock:
                state.archives[(name, version)] = archive
                state.cksums[(name, version)] = cksum
                state.index_lines.setdefault(name, {})[version] = line
                state.put_events[-1]['result'] = 'stored'
                state.put_events[-1]['cksum'] = cksum
            self._send(200, '{"warnings":{"invalid_categories":[],"invalid_badges":[],"other":[]}}',
                       'application/json')

    return Handler


class ObservingRunner:
    def __init__(self):
        self.events = []
        self.lock = threading.Lock()

    def __call__(self, cmd, **kwargs):
        start = time.monotonic()
        result = subprocess.run(cmd, **kwargs)
        elapsed = round(time.monotonic() - start, 3)
        text = (result.stdout or '') + '\n' + (result.stderr or '')
        with self.lock:
            self.events.append({
                'cmd': [str(c) for c in cmd],
                'returncode': result.returncode,
                'elapsed_seconds': elapsed,
                'start_monotonic': start,
                'end_monotonic': time.monotonic(),
                'retryable_error': is_retryable_publish_error(text) if result.returncode != 0 else False,
                'stderr_tail': (result.stderr or '')[-1200:],
                'stdout_tail': (result.stdout or '')[-600:],
            })
        return result

    def publish_events_for(self, crate=None):
        events = []
        for event in self.events:
            cmd = event['cmd']
            if 'cargo' in ' '.join(cmd) and 'publish' in cmd and '-p' in cmd:
                if crate is None or cmd[cmd.index('-p') + 1] == crate:
                    events.append(event)
        return events

    def preflight_events(self):
        return [e for e in self.events if 'publish' in e['cmd'] and '--workspace' in e['cmd']]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--receipt', type=Path, default=None)
    parser.add_argument('--skip-verify-registry', action='store_true',
                        help='internal diagnostic flag only; CI runs full consumer verification')
    args = parser.parse_args()

    for relative in ('web/public/demo/motion-photo.jpg', 'web/public/demo/motion.mp4',
                     'fixtures/syntax/aac-direct.mp4', 'fixtures/syntax/aac-pce-wave.mov'):
        if not (ROOT / relative).is_file():
            raise RuntimeError('required tracked verification fixture missing: ' + relative)

    started = time.monotonic()
    base_tmp = tempfile.TemporaryDirectory(prefix='llp-local-sparse-e2e-')
    work = Path(base_tmp.name)
    try:
        src = work / 'src'
        src.mkdir()
        archive_file = work / 'source.tar'
        with archive_file.open('wb') as fh:
            subprocess.run(['git', 'archive', 'HEAD'], cwd=ROOT, check=True, stdout=fh)
        with tarfile.open(archive_file) as tar:
            tar.extractall(src, filter='data')
        head_sha = subprocess.run(['git', 'rev-parse', 'HEAD'], cwd=ROOT, check=True,
                                  text=True, capture_output=True).stdout.strip()

        crates = workspace_crates(src)
        crates = [{**c, 'deps': c['deps']} for c in crates]
        local_names = {c['name'] for c in crates}
        versions = {c['version'] for c in crates}
        if len(versions) != 1:
            raise RuntimeError(f'workspace crate versions differ: {versions}')
        version = next(iter(versions))

        runner = ObservingRunner()
        # 1. Simulate the CI-verified archive hashes (precomputed in an isolated target dir).
        shared_target = work / 'shared-cargo-target'
        expected_hashes = package_workspace_hashes(version, crates, toolchain=PACKAGING_TOOLCHAIN,
                                                   runner=runner, root=src, target_dir=shared_target)
        seed_dry_run_count = len(runner.preflight_events())
        print(f'[e2e] workspace version={version}, preflight CI-expected hashes computed '
              f'({len(expected_hashes)} crates)', flush=True)

        names_order = [c['name'] for c in crates]
        http500_crate = names_order[2]
        state = SparseRegistryState(local_names, work, http500_crate)
        server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), make_handler(state))
        state.port = server.server_address[1]
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()

        def consumer_metadata(label, requirements):
            directory = work / label
            (directory / 'src').mkdir(parents=True, exist_ok=True)
            dep_lines = ''.join(f'{name} = "={version}"\n' for name in requirements)
            (directory / 'Cargo.toml').write_text(
                f'[package]\nname="e2e-consumer"\nversion="0.0.0"\nedition="2021"\n'
                f'[workspace]\n[dependencies]\n{dep_lines}')
            (directory / 'src/main.rs').write_text('fn main() {}\n')
            cargo_home = work / f'{label}-cargo-home'
            cargo_home.mkdir(parents=True, exist_ok=True)
            (cargo_home / 'config.toml').write_text(
                f'[source.crates-io]\nreplace-with = "llp-loopback-source"\n\n'
                f'[source.llp-loopback-source]\nregistry = "{state.sparse_index_url}"\n')
            env = {**os.environ, 'CARGO_HOME': str(cargo_home)}
            env.pop('CARGO_REGISTRY_TOKEN', None)
            env['NO_PROXY'] = '127.0.0.1,localhost,' + env.get('NO_PROXY', '')
            env['no_proxy'] = env['NO_PROXY']
            cmd = ['rustup', 'run', PACKAGING_TOOLCHAIN, 'cargo', 'metadata', '--format-version', '1']
            proc = subprocess.run(cmd, cwd=directory, env=env, capture_output=True, text=True, timeout=900)
            parsed = json.loads(proc.stdout) if proc.returncode == 0 else None
            return proc, parsed

        def assert_liblivephoto_source_packages(parsed):
            found = set()
            for package in parsed['packages']:
                if package['name'] in local_names:
                    if package['version'] != version:
                        raise RuntimeError(f"consumer resolved wrong version: {package}")
                    source = package['source'] or ''
                    if source not in ('registry+https://github.com/rust-lang/crates.io-index',
                                      'sparse+' + state.sparse_index_url):
                        raise RuntimeError('consumer resolved workspace crate from non-registry source: ' + source)
                    found.add(package['name'])
            return sorted(found)

        try:
            # Confirm Cargo's HTTP-500 message from our server is non-retryable.
            non_retryable_check = 'status 500 Internal Server Error'
            if is_retryable_publish_error(non_retryable_check):
                raise RuntimeError('HTTP 500 synthetic failure would be retried; adjust fault for test')

            # 0. Pre-publish: external consumer must not resolve any unpublished workspace crate.
            pre_proc, _ = consumer_metadata('consumer-pre-publish', ['liblivephoto'])
            if pre_proc.returncode == 0 or 'liblivephoto' not in pre_proc.stderr:
                raise RuntimeError('pre-publish consumer unexpectedly resolved unpublished liblivephoto: '
                                   + pre_proc.stdout[-300:] + pre_proc.stderr[-500:])

            # Run 1: first two crates publish; third crate gets an HTTP 500 -> immediate abort, no retry.
            run1_error = None
            t_run1 = time.monotonic()
            try:
                publish_crates(crates, version, expected_hashes, upload=True,
                               api_base=state.api_base, registry_index=state.sparse_index_url,
                               toolchain=PACKAGING_TOOLCHAIN, index_timeout=180, root=src,
                               runner=runner, token='llp-loopback-token', target_dir=shared_target)
            except RuntimeError as exc:
                run1_error = str(exc)
            run1_elapsed = round(time.monotonic() - t_run1, 2)
            if run1_error is None or http500_crate not in run1_error:
                raise RuntimeError(f'Run 1 did not abort on {http500_crate} HTTP 500: {run1_error}')

            present_after_run1 = sorted({name for (name, _ver) in state.archives})
            expected_after_run1 = sorted(names_order[:2])
            if present_after_run1 != expected_after_run1:
                raise RuntimeError(
                    f'unexpected partial registry state after Run 1: {present_after_run1} vs {expected_after_run1}; '
                    f'run1_error={run1_error[-800:]}')

            bridge_events_run1 = runner.publish_events_for(http500_crate)
            if len(bridge_events_run1) != 1 or bridge_events_run1[0]['returncode'] == 0 or bridge_events_run1[0]['retryable_error']:
                raise RuntimeError('HTTP 500 crate must be attempted exactly once and be non-retryable: '
                                   + json.dumps(bridge_events_run1))
            http500_puts_run1 = [p for p in state.put_events if p['name'] == http500_crate]
            if len(http500_puts_run1) != 1 or http500_puts_run1[0].get('result') != 'injected_http_500':
                raise RuntimeError(f'HTTP 500 crate PUT count in Run 1 must be 1: {http500_puts_run1}')

            # Partial visibility: published liblivephoto resolves from loopback; unpublished cli does not.
            part_proc, part_meta = consumer_metadata('consumer-partial-liblivephoto', ['liblivephoto'])
            if part_proc.returncode != 0:
                raise RuntimeError('published prefix liblivephoto did not resolve after Run 1: ' + part_proc.stderr[-800:])
            partial_resolved = assert_liblivephoto_source_packages(part_meta)
            if set(partial_resolved) != {names_order[0], names_order[1]}:
                raise RuntimeError(f'unexpected liblivephoto crates resolved from partial registry: {partial_resolved}')
            cli_partial_proc, _ = consumer_metadata('consumer-partial-cli', ['liblivephoto-cli'])
            if cli_partial_proc.returncode == 0 or 'liblivephoto-cli' not in cli_partial_proc.stderr:
                raise RuntimeError('unpublished liblivephoto-cli unexpectedly resolved after Run 1')
            partial_liblivephoto_downloads = sorted({
                n for (n, _v, _t) in state.local_downloads
                if n in local_names
            })
            if names_order[1] not in partial_liblivephoto_downloads:
                raise RuntimeError('partial consumer did not download liblivephoto .crate from loopback: '
                                   + str(partial_liblivephoto_downloads))

            # Run 2: brand-new process-equivalent invocation on the same HTTP registry state.
            runner_before_run2 = len(runner.events)
            t_run2 = time.monotonic()
            summary2 = publish_crates(crates, version, expected_hashes, upload=True,
                                      api_base=state.api_base, registry_index=state.sparse_index_url,
                                      toolchain=PACKAGING_TOOLCHAIN, index_timeout=180, root=src,
                                      runner=runner, token='llp-loopback-token', target_dir=shared_target)
            run2_elapsed = round(time.monotonic() - t_run2, 2)
            if summary2['status'] != 'all_present':
                raise RuntimeError('Run 2 did not reach all_present: ' + json.dumps(summary2))
            first_two_actions = [item['action'] for item in summary2['crates'][:2]]
            if first_two_actions != ['skipped_already_present', 'skipped_already_present']:
                raise RuntimeError('Run 2 did not skip already-uploaded crates: ' + str(first_two_actions))
            for item in summary2['crates'][2:]:
                if item['action'] != 'published':
                    raise RuntimeError('Run 2 unexpected action for missing crate: ' + json.dumps(item))

            run2_events = runner.events[runner_before_run2:]
            run2_preflight = [e for e in run2_events if 'publish' in e['cmd'] and '--workspace' in e['cmd']]
            if len(run2_preflight) != 1 or run2_preflight[0]['returncode'] != 0:
                raise RuntimeError('Run 2 did not run isolated preflight before publishing')
            if len(runner.preflight_events()) - seed_dry_run_count != 2:
                raise RuntimeError('each publish_crates invocation must run preflight exactly once')

            # Run 3: full idempotency no-op (zero upload PUTs, zero per-crate cargo publish processes).
            puts_before_run3 = len(state.put_events)
            events_before_run3 = len(runner.events)
            summary3 = publish_crates(crates, version, expected_hashes, upload=True,
                                      api_base=state.api_base, registry_index=state.sparse_index_url,
                                      toolchain=PACKAGING_TOOLCHAIN, index_timeout=180, root=src,
                                      runner=runner, token='llp-loopback-token', target_dir=shared_target)
            if summary3['status'] != 'all_present' or any(
                    item['action'] != 'skipped_already_present' for item in summary3['crates']):
                raise RuntimeError('Run 3 was not an all-present no-op: ' + json.dumps(summary3))
            new_puts_run3 = len(state.put_events) - puts_before_run3
            run3_pkg_publish_events = [
                e for e in runner.events[events_before_run3:]
                if 'publish' in e['cmd'] and '-p' in e['cmd']
            ]
            if new_puts_run3 != 0 or run3_pkg_publish_events:
                raise RuntimeError(f'Run 3 performed uploads: puts={new_puts_run3}, events={run3_pkg_publish_events}')

            # Every upload HTTP PUT must have carried our token; bridge PUT attempted twice (500 then success).
            if state.bad_auth_puts != 0 or any(not p['auth_ok'] for p in state.put_events):
                raise RuntimeError('an upload PUT arrived without the expected authorization token')
            http500_put_attempts = [p for p in state.put_events if p['name'] == http500_crate]
            if len(http500_put_attempts) != 2:
                raise RuntimeError(f'{http500_crate} PUT attempts != 2: {http500_put_attempts}')

            # Server-stored bytes must equal CI-expected preflight hashes for all six crates.
            uploaded_hashes = {f'{n}-{v}.crate': hashlib.sha256(data).hexdigest()
                               for (n, v), data in state.archives.items()}
            if uploaded_hashes != expected_hashes:
                raise RuntimeError('uploaded archive SHA-256 differs from preflight workspace hashes')

            verify_report = None
            verify_downloads = []
            if not args.skip_verify_registry:
                manifest_file = work / 'release-manifest.json'
                manifest_file.write_text(json.dumps({
                    'version': version,
                    'implementation_sha': head_sha,
                    'assets': expected_hashes,
                }, indent=2) + '\n')
                receipt_file = work / 'registry-verification.json'
                downloads_before = len(state.local_downloads)
                cmd = [sys.executable, str(Path(__file__).with_name('verify_registry.py')),
                       '--version', version, '--manifest', str(manifest_file),
                       '--receipt', str(receipt_file), '--api-base', state.api_base,
                       '--registry-index', state.sparse_index_url]
                verify_env = {**os.environ}
                subprocess.run(cmd, cwd=ROOT, env=verify_env, check=True, text=True,
                               timeout=1800)
                verify_report = json.loads(receipt_file.read_text())
                verify_downloads = sorted({n for (n, _v, _t) in state.local_downloads[downloads_before:]})
                if verify_report['status'] != 'published_and_verified':
                    raise RuntimeError('verify_registry receipt status not passing')
                if not {'liblivephoto', 'liblivephoto-format', 'liblivephoto-cli'} <= set(verify_downloads):
                    raise RuntimeError('external consumer and installed CLI did not both download '
                                       'LibLivePhoto crates from loopback registry: ' + str(verify_downloads))

            receipt = {
                'status': 'PASS',
                'test': 'test_local_sparse_publish',
                'version': version,
                'implementation_sha': head_sha,
                'toolchain': PACKAGING_TOOLCHAIN,
                'crates_in_publish_order': names_order,
                'expected_and_uploaded_sha256_equal': True,
                'archive_sha256': expected_hashes,
                'fault_and_lifecycle': {
                    'http_500_crate': http500_crate,
                    'run1_error_tail': run1_error[-700:],
                    'run1_elapsed_seconds': run1_elapsed,
                    'run1_http500_cargo_publish_calls': len(bridge_events_run1),
                    'run1_http500_put_attempts': len(http500_puts_run1),
                    'present_after_run1': present_after_run1,
                    'partial_consumer_liblivephoto_resolved_crates': partial_resolved,
                    'partial_consumer_cli_rejected': True,
                    'partial_liblivephoto_downloads_from_loopback': partial_liblivephoto_downloads,
                    'run2_status': summary2['status'],
                    'run2_actions': [item['action'] for item in summary2['crates']],
                    'run2_elapsed_seconds': run2_elapsed,
                    'run3_status': summary3['status'],
                    'run3_new_upload_puts': new_puts_run3,
                    'run3_cargo_publish_pkg_calls': len(run3_pkg_publish_events),
                    'pre_publish_consumer_liblivephoto_stderr_tail': pre_proc.stderr[-500:],
                    'script_preflight_workspace_dry_runs': len(runner.preflight_events()) - seed_dry_run_count,
                },
                'transport_security': {
                    'loopback_origin': state.origin,
                    'all_uploads_had_expected_authorization': state.bad_auth_puts == 0,
                    'liblivephoto_crates_ever_proxied_upstream': len(state.upstream_liblivephoto_attempts),
                    'verify_registry_downloads_from_loopback': verify_downloads,
                },
                'verify_registry_receipt': verify_report,
                'total_elapsed_seconds': round(time.monotonic() - started, 2),
            }
            text = json.dumps(receipt, indent=2) + '\n'
            if args.receipt:
                args.receipt.parent.mkdir(parents=True, exist_ok=True)
                args.receipt.write_text(text)
            print(text, flush=True)
        finally:
            server.shutdown()
            server.server_close()
    finally:
        base_tmp.cleanup()


if __name__ == '__main__':
    main()
