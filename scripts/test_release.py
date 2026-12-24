#!/usr/bin/env python3
"""Reject stale/dirty sources, later CI failures and corrupted release assets."""
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import sys
import tempfile
import unittest
from unittest.mock import patch
import subprocess
import zipfile

import publish_release
import prepare_release
from prepare_release import (
    WORKFLOWS,
    release_notes,
    require_new_release,
    select_runs,
    verify_identity,
    verify_jobs_success,
    verify_prepared_assets_local,
    verify_sdk,
    wait_for_ci,
)
from publish_release import validate_candidate

SHA = 'a' * 40


class ReleaseChecks(unittest.TestCase):
    def test_verification_jobs_check_out_and_verify_the_requested_sha(self):
        root = Path(__file__).resolve().parents[1]
        workflow = (root / '.github/workflows/verify.yml').read_text()
        revision = '${{ github.event.pull_request.head.sha || github.sha }}'
        steps = re.split(r'^      - ', workflow, flags=re.M)[1:]
        checkouts = [step for step in steps if step.startswith('uses: actions/checkout@')]
        gates = [step for step in steps if step.startswith('name: Verify exact checked-out head\n')]
        self.assertTrue(checkouts)
        self.assertTrue(gates)
        for checkout in checkouts:
            self.assertIn(f'          ref: {revision}\n', checkout)
        with tempfile.TemporaryDirectory() as directory:
            def git(*args):
                return subprocess.run(['git', *args], cwd=directory, check=True,
                                      text=True, capture_output=True).stdout.strip()
            git('init', '--quiet')
            commits = []
            for title in ['previous head', 'requested head']:
                git('-c', 'user.name=Verification', '-c', 'user.email=verification@example.invalid',
                    '-c', 'commit.gpgsign=false', 'commit', '--quiet', '--allow-empty', '-m', title)
                commits.append(git('rev-parse', 'HEAD'))
            for gate in gates:
                self.assertIn(f'          EXPECTED_HEAD: {revision}\n', gate)
                command = re.search(r'^        run: (.+)$', gate, re.M).group(1)
                for expected, correct in [(commits[0], False), (commits[1], True)]:
                    with self.subTest(expected=expected, correct=correct):
                        run = subprocess.run(['bash', '-c', command], cwd=directory, timeout=10,
                                             env={**os.environ, 'EXPECTED_HEAD': expected})
                        self.assertEqual(run.returncode == 0, correct)

    def test_all_gate_workflows_run_on_every_main_push_and_verify_checkout_sha(self):
        root = Path(__file__).resolve().parents[1]
        revision = '${{ github.event.pull_request.head.sha || github.sha }}'
        gate_bodies = []
        with tempfile.TemporaryDirectory() as directory:
            subprocess.run(['git', 'init', '--quiet', directory], check=True)

            def git(*args):
                return subprocess.run(['git', *args], cwd=directory, check=True,
                                      text=True, capture_output=True).stdout.strip()

            commits = []
            for title in ['first', 'second']:
                git('-c', 'user.name=T', '-c', 'user.email=t@example.invalid',
                    '-c', 'commit.gpgsign=false', 'commit', '--quiet', '--allow-empty', '-m', title)
                commits.append(git('rev-parse', 'HEAD'))

            for name in WORKFLOWS:
                text = (root / '.github/workflows' / name).read_text()
                on_block = text.split('on:\n', 1)[1].split('\npermissions:', 1)[0]
                push_block = on_block.split('  push:\n', 1)[1].split('\n  pull_request:', 1)[0]
                self.assertIn('branches: [main]', push_block, name)
                self.assertNotIn('paths:', push_block, name)
                self.assertNotIn('paths-ignore:', push_block, name)

                jobs_text = text.split('\njobs:\n', 1)[1]
                matches = list(re.finditer(r'^  ([A-Za-z0-9_-]+):\n', jobs_text, re.M))
                checked_jobs = 0
                for index, match in enumerate(matches):
                    end = matches[index + 1].start() if index + 1 < len(matches) else len(jobs_text)
                    body = jobs_text[match.start():end]
                    if 'actions/checkout@' not in body:
                        continue
                    checked_jobs += 1
                    self.assertIn(f'ref: {revision}', body, (name, match.group(1)))
                    self.assertEqual(body.count('name: Verify exact checked-out head\n'), 1,
                                     (name, match.group(1)))
                    gate = re.search(
                        r'      - name: Verify exact checked-out head\n(.*?)(?=\n      - |\Z)',
                        body, re.S).group(1)
                    self.assertIn(f'EXPECTED_HEAD: {revision}', gate)
                    command = re.search(r'run: (.+)', gate).group(1)
                    for expected, ok in [(commits[0], False), (commits[1], True)]:
                        result = subprocess.run(['bash', '-c', command], cwd=directory, timeout=10,
                                                env={**os.environ, 'EXPECTED_HEAD': expected})
                        self.assertEqual(result.returncode == 0, ok, (name, match.group(1)))
                self.assertGreater(checked_jobs, 0, name)
                gate_bodies.append(name)

    def test_every_workflow_job_bounds_its_runtime(self):
        root = Path(__file__).resolve().parents[1]
        for path in sorted((root / '.github/workflows').glob('*.yml')):
            jobs_text = path.read_text().split('\njobs:\n', 1)[1]
            matches = list(re.finditer(r'^  ([A-Za-z0-9_-]+):\n', jobs_text, re.M))
            self.assertTrue(matches, path.name)
            for index, match in enumerate(matches):
                end = matches[index + 1].start() if index + 1 < len(matches) else len(jobs_text)
                body = jobs_text[match.start():end]
                timeout = re.search(r'^    timeout-minutes: (\d+)$', body, re.M)
                self.assertIsNotNone(timeout, (path.name, match.group(1)))
                self.assertTrue(0 < int(timeout.group(1)) <= 120, (path.name, match.group(1)))

    def test_code_workflows_skip_docs_only_pull_requests(self):
        root = Path(__file__).resolve().parents[1]
        patterns = ("'**/*.md'", "'docs/**'", "'.agents/**'", "'scripts/check_markdown_links.py'",
                    "'scripts/check_translations.py'")
        for name in ('verify.yml', 'apple-web.yml', 'android.yml'):
            text = (root / '.github/workflows' / name).read_text()
            pull_request = text.split('  pull_request:\n', 1)[1].split('permissions:', 1)[0]
            for pattern in patterns:
                self.assertIn(pattern, pull_request, (name, pattern))

    def test_custom_target_dir_stays_inside_cached_workspace_target(self):
        root = Path(__file__).resolve().parents[1]
        workflow = (root / '.github/workflows/verify.yml').read_text()
        self.assertNotIn('runner.temp }}/llp-custom-target', workflow)
        self.assertEqual(workflow.count('CARGO_TARGET_DIR: ${{ github.workspace }}/target/llp-custom-target'), 4)
        self.assertIn('target/llp-custom-target/package/*.crate', workflow)

    def test_no_push_triggered_workflow_has_write_token_and_no_draft_false_anywhere(self):
        root = Path(__file__).resolve().parents[1]
        for path in (root / '.github/workflows').glob('*.yml'):
            text = path.read_text()
            if '\non:\n' in text:
                on_block = text.split('\non:\n', 1)[1]
                on_block = on_block.split('\npermissions:', 1)[0].split('\nconcurrency:', 1)[0]
                if re.search(r'^  push:', on_block, re.M):
                    self.assertNotIn('contents: write', text, path.name)
                    self.assertNotIn('secrets.', text, path.name)
        for rel in ['.github/workflows/release.yml', 'scripts/prepare_release.py', 'scripts/publish_release.py']:
            self.assertNotIn('--draft=false', (root / rel).read_text(), rel)

        release = (root / '.github/workflows/release.yml').read_text()
        on_block = release.split('on:\n', 1)[1].split('\npermissions:', 1)[0]
        self.assertNotIn('push:', on_block)
        self.assertNotIn('default:', on_block)
        self.assertIn('ref: ${{ inputs.commit }}', release)
        self.assertIn('EXPECTED_HEAD: ${{ inputs.commit }}', release)
        self.assertNotIn('publish-v0.1.0.yml', {p.name for p in (root / '.github/workflows').iterdir()})
        for path in (root / '.github/workflows').glob('*.yml'):
            self.assertNotIn('publish-v0.1.0', path.read_text())

    def test_packet_reader_install_has_bounded_network_and_lock_waits(self):
        root = Path(__file__).resolve().parents[1]
        workflow = (root / '.github/workflows/verify.yml').read_text()
        steps = re.split(r'^      - ', workflow, flags=re.M)[1:]
        step = next(step for step in steps if step.startswith('name: Inspect independent packet reader\n'))
        job_limit = re.search(r'^        timeout-minutes: (\d+)$', step, re.M)
        self.assertIsNotNone(job_limit)
        self.assertIn(int(job_limit.group(1)), range(1, 6))
        options = re.search(r'apt_options=\(([^\n]*)\)', step)
        self.assertIsNotNone(options)
        options = dict(token.split('=', 1) for token in shlex.split(options.group(1)) if '=' in token)
        for key, maximum in [('Acquire::Retries', 2), ('Acquire::http::Timeout', 30),
                             ('Acquire::https::Timeout', 30), ('DPkg::Lock::Timeout', 60)]:
            with self.subTest(key=key):
                self.assertIn(int(options[key]), range(1, maximum + 1))
        for subcommand in ['update', 'install']:
            with self.subTest(subcommand=subcommand):
                self.assertIn(f'sudo apt-get "${{apt_options[@]}}" {subcommand}', step)

    def test_c_consumer_uses_its_platform_file_api_for_input_and_output(self):
        root = Path(__file__).resolve().parents[1]
        consumer = (root / 'native/acceptance/consumer.c').read_text()
        helper = re.search(r'static FILE \*open_file\([^\n]+\) \{\n(.*?)\n\}', consumer, re.S)
        self.assertIsNotNone(helper)
        windows, portable = helper.group(1).split('#else', 1)
        self.assertIn('#ifdef _WIN32', windows)
        self.assertIn('fopen_s(', windows)
        self.assertIn('fopen(', portable)
        for mode in ['rb', 'wb']:
            with self.subTest(mode=mode):
                self.assertRegex(consumer, rf'open_file\([^\n]+,"{mode}"\)')

    def runs(self):
        return [{'path': '.github/workflows/' + name, 'id': i, 'run_number': 1,
                 'head_sha': SHA, 'head_branch': 'main', 'event': 'push',
                 'status': 'completed', 'conclusion': 'success'}
                for i, name in enumerate(WORKFLOWS)]

    def test_latest_failure_and_missing_exact_main_run_block_preparation(self):
        runs = self.runs()
        self.assertEqual(len(select_runs(runs, SHA)), 4)
        later = {**runs[0], 'run_number': 2, 'conclusion': 'failure'}
        with self.assertRaises(RuntimeError):
            select_runs(runs + [later], SHA)
        runs[0]['head_sha'] = 'b' * 40
        with self.assertRaises(RuntimeError):
            select_runs(runs, SHA)

    def test_select_runs_handles_ref_suffixed_paths(self):
        runs = [{**run, 'path': run['path'] + '@refs/heads/main'} for run in self.runs()]
        self.assertEqual(len(select_runs(runs, SHA)), 4)

    def test_job_results_reject_skipped_cancelled_empty_and_uninspected(self):
        good = {'jobs': [{'conclusion': 'success'}], 'total_count': 1}
        verify_jobs_success(good)
        for bad in (
            {'jobs': [], 'total_count': 0},
            {'jobs': [{'conclusion': 'skipped'}], 'total_count': 1},
            {'jobs': [{'conclusion': 'cancelled'}], 'total_count': 1},
            {'jobs': [{'conclusion': 'neutral'}], 'total_count': 1},
            {'jobs': [{'conclusion': None}], 'total_count': 1},
            {'jobs': [{'conclusion': 'success'}], 'total_count': 101},
        ):
            with self.subTest(bad=bad):
                with self.assertRaises(RuntimeError):
                    verify_jobs_success(bad)

    def test_wrong_sha_version_and_dirty_artifacts_are_rejected(self):
        receipt = {'implementation_sha': SHA, 'version': '0.1.0', 'working_tree_clean': True}
        verify_identity(receipt, SHA, '0.1.0')
        for change in ({'implementation_sha': 'b' * 40}, {'version': '0.2.0'},
                       {'working_tree_clean': False}, {'working_tree_clean': None}):
            with self.assertRaises(RuntimeError):
                verify_identity({**receipt, **change}, SHA, '0.1.0')

    def test_existing_tags_and_uncertain_remote_errors_block_preparation(self):
        fake = FakeGitHub()
        run = lambda cmd, **kwargs: fake.gh(*cmd[1:])
        with patch('prepare_release.subprocess.run', side_effect=run):
            require_new_release('owner/repo', '0.1.0')
        for setup in (lambda: fake.tags.__setitem__('v0.1.0', SHA),
                      lambda: fake.releases.__setitem__(1, {'id': 1, 'tag_name': 'v0.1.0', 'draft': False})):
            fake.tags.clear()
            fake.releases.clear()
            setup()
            with patch('prepare_release.subprocess.run', side_effect=run):
                with self.assertRaises(RuntimeError):
                    require_new_release('owner/repo', '0.1.0')
        error = subprocess.CompletedProcess([], 1, '', 'HTTP 500')
        with patch('prepare_release.subprocess.run', return_value=error):
            with self.assertRaises(RuntimeError):
                require_new_release('owner/repo', '0.1.0')

    def test_recover_existing_draft_only_when_matching_sha_and_open_draft(self):
        def api_runner(fake):
            def run(cmd, **kwargs):
                return fake.gh(*cmd[1:])
            return run

        def fake_json(fake, *args):
            result = fake.gh(*args)
            if result.returncode != 0:
                raise RuntimeError(result.stderr)
            return json.loads(result.stdout)

        def check(fake, allow, sha=SHA):
            with patch('prepare_release.subprocess.run', side_effect=api_runner(fake)), \
                    patch('prepare_release.gh_json', side_effect=lambda *a: fake_json(fake, *a)):
                prepare_release.require_new_or_matching_draft('owner/repo', '0.2.0', sha, allow)

        # Brand-new version works whether or not recovery mode is enabled.
        check(FakeGitHub(), False)
        check(FakeGitHub(), True)

        # A real open draft has no git tag ref until published; target_commitish
        # records the candidate commit and is accepted only in recovery mode.
        draft = FakeGitHub()
        with tempfile.TemporaryDirectory() as tmp:
            draft_notes = write_prepared_fixture(Path(tmp) / 'recover', SHA, '0.2.0') / 'notes.md'
            draft.gh('release', 'create', 'v0.2.0', '--repo', '21Z121Z1/LibLivePhoto',
                     '--target', SHA, '--title', 'v0.2.0', '--draft', '--notes-file', str(draft_notes), check=True)
        self.assertNotIn('v0.2.0', draft.tags)
        check(draft, True, SHA)
        with self.assertRaises(RuntimeError):
            check(draft, False, SHA)
        with self.assertRaises(RuntimeError):
            check(draft, True, 'b' * 40)

        # Legacy draft that already has a matching tag ref is still recoverable.
        tagged = FakeGitHub()
        tagged.tags['v0.2.0'] = SHA
        tagged.releases[1] = {'id': 1, 'tag_name': 'v0.2.0', 'draft': True, 'target_commitish': SHA}
        check(tagged, True, SHA)
        tagged.tags['v0.2.0'] = 'b' * 40
        with self.assertRaises(RuntimeError):
            check(tagged, True, SHA)

        # Wrong SHA, non-draft, orphan tag, unpublished draft whose tag_name was
        # normalized to untagged-*, and an HTTP 500 all refuse.
        wrong_sha = FakeGitHub()
        wrong_sha.releases[1] = {'id': 1, 'tag_name': 'v0.2.0', 'draft': True, 'target_commitish': 'b' * 40}
        published = FakeGitHub()
        published.tags['v0.2.0'] = SHA
        published.releases[1] = {'id': 1, 'tag_name': 'v0.2.0', 'draft': False, 'target_commitish': SHA}
        orphan = FakeGitHub()
        orphan.tags['v0.2.0'] = SHA
        renamed = FakeGitHub()
        renamed.releases[1] = {'id': 1, 'name': 'v0.2.0', 'tag_name': 'untagged-abc',
                               'draft': True, 'target_commitish': SHA}
        for fake in (wrong_sha, published, orphan, renamed):
            with self.assertRaises(RuntimeError):
                check(fake, True)
        with patch('prepare_release.subprocess.run',
                   return_value=subprocess.CompletedProcess([], 1, '', 'HTTP 500')):
            with self.assertRaises(RuntimeError):
                prepare_release.require_new_or_matching_draft('owner/repo', '0.2.0', SHA, True)

    def test_tampered_sdk_bytes_are_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / 'sdk.zip'
            manifest = {'implementation_sha': SHA, 'version': '0.1.0', 'working_tree_clean': True,
                        'files': {'bin/llp': hashlib.sha256(b'original').hexdigest()}}
            for value in (b'original', b'changed'):
                with zipfile.ZipFile(path, 'w') as archive:
                    archive.writestr('manifest.json', json.dumps(manifest))
                    archive.writestr('bin/llp', value)
                if value == b'original':
                    verify_sdk(path, SHA, '0.1.0')
                else:
                    with self.assertRaises(RuntimeError):
                        verify_sdk(path, SHA, '0.1.0')

    def test_wait_only_retries_pending_ci_and_respects_deadline(self):
        runs = self.runs()
        pending = [{**r, 'status': 'in_progress', 'conclusion': None} for r in runs]
        responses = [{'total_count': 4, 'workflow_runs': r} for r in [pending, runs]]
        with patch('prepare_release.gh_json', side_effect=responses), patch('prepare_release.time.sleep') as sleep:
            self.assertEqual(len(wait_for_ci('owner/repo', SHA, 30)), 4)
            sleep.assert_called_once()
        failed = [{**runs[0], 'conclusion': 'failure'}]
        with patch('prepare_release.gh_json', return_value={'total_count': 1, 'workflow_runs': failed}), patch('prepare_release.time.sleep') as sleep:
            with self.assertRaises(RuntimeError):
                wait_for_ci('owner/repo', SHA, 30)
            sleep.assert_not_called()
        with patch('prepare_release.gh_json', return_value={'total_count': 0, 'workflow_runs': []}):
            with self.assertRaises(TimeoutError):
                wait_for_ci('owner/repo', SHA, 0)

    def test_publisher_refuses_stale_dirty_wrong_repo_ref_and_version(self):
        source = {'version': '0.1.0', 'implementation_sha': SHA, 'working_tree_clean': True}
        validate_candidate(source, source, '21Z121Z1/LibLivePhoto', SHA, 'refs/heads/main', '0.1.0')
        for change in ({'version': '0.2.0'}, {'implementation_sha': 'b'*40}, {'working_tree_clean': False},
                       {'working_tree_clean': None}):
            with self.assertRaises(RuntimeError):
                validate_candidate({**source, **change}, source, '21Z121Z1/LibLivePhoto', SHA, 'refs/heads/main', '0.1.0')
        for repo, ref in [('owner/repo', 'refs/heads/main'), ('21Z121Z1/LibLivePhoto', 'refs/heads/feature')]:
            with self.assertRaises(RuntimeError):
                validate_candidate(source, source, repo, SHA, ref, '0.1.0')
        # Version is an explicit parameter, never hardcoded to 0.1.0.
        v2 = {'version': '0.2.0', 'implementation_sha': SHA, 'working_tree_clean': True}
        validate_candidate(v2, v2, '21Z121Z1/LibLivePhoto', SHA, 'refs/heads/main', '0.2.0')
        with self.assertRaises(RuntimeError):
            validate_candidate(v2, v2, '21Z121Z1/LibLivePhoto', SHA, 'refs/heads/main', '0.1.0')

    def test_release_notes_include_both_languages_and_tag_scoped_links(self):
        body = release_notes('21Z121Z1/LibLivePhoto', '0.1.0', SHA)
        for value in ['## English', '## 简体中文', 'First ordinary release', '首个普通版本',
                      '/blob/v0.1.0/COMPATIBILITY.md#device-verification',
                      '/blob/v0.1.0/COMPATIBILITY.zh-CN.md#实机验证']:
            self.assertIn(value, body)
        self.assertNotIn('](../', body)

    def test_release_note_relative_links_resolve_to_repository_files(self):
        root = Path(__file__).resolve().parents[1]
        files = sorted((root / 'release-notes').glob('*.md'))
        self.assertTrue(files)
        for path in files:
            text = path.read_text()
            for target in re.findall(r'\]\(([^)]+)\)', text):
                if re.match(r'[A-Za-z][A-Za-z0-9+.-]*:', target) or target.startswith('#'):
                    continue
                rel = target.split('#', 1)[0]
                self.assertTrue((path.parent / rel).resolve().is_file(), (str(path), target))


def write_prepared_fixture(directory, sha=SHA, version='0.2.0', manifest_sha=None, runs=None):
    out = Path(directory)
    assets = out / 'assets'
    assets.mkdir(parents=True, exist_ok=True)
    crates = publish_release.workspace_crates()
    hashes = {}
    for crate in crates:
        name = f"{crate['name']}-{version}.crate"
        payload = f"archive-{crate['name']}-{version}".encode()
        (assets / name).write_bytes(payload)
        hashes[name] = hashlib.sha256(payload).hexdigest()
    extra = 'host-sdk.zip'
    (assets / extra).write_bytes(b'host-sdk-bytes')
    hashes[extra] = hashlib.sha256(b'host-sdk-bytes').hexdigest()
    for name, digest_hex in hashes.items():
        (assets / (name + '.sha256')).write_text(f'{digest_hex}  {name}\n')
    manifest = {
        'version': version,
        'implementation_sha': manifest_sha or sha,
        'assets': hashes,
        'runs': runs if runs is not None else {name: 'https://example.invalid/run' for name in WORKFLOWS},
    }
    manifest_path = assets / 'release-manifest.json'
    manifest_path.write_text(json.dumps(manifest, indent=2) + '\n')
    m_digest = hashlib.sha256(manifest_path.read_bytes()).hexdigest()
    (assets / 'release-manifest.json.sha256').write_text(f'{m_digest}  release-manifest.json\n')
    (out / 'notes.md').write_text('# Notes\n\nPrepared candidate.\n')
    return out


class FakeGitHub:
    def __init__(self, sha=SHA, version='0.2.0'):
        self.sha = sha
        self.main_sha = sha
        self.version = version
        self.tags = {}
        self.releases = {}
        self.assets = {}
        self.notes = {}
        self.mutations = []
        self.commands = []
        self.next_id = 1
        self.corrupt_upload = False
        self.corrupt_download = False

    def _rid(self):
        value = self.next_id
        self.next_id += 1
        return value

    def _not_found(self):
        return subprocess.CompletedProcess([], 1, '', 'gh: Not Found (HTTP 404)')

    def _find_release(self, tag):
        for rel in self.releases.values():
            if rel['tag_name'] == tag:
                return rel
        return None

    def gh(self, *args, timeout=90, check=False):
        args = [str(a) for a in args]
        self.commands.append(args)
        rc, stdout, stderr = self._dispatch(args)
        if check and rc != 0:
            raise RuntimeError(stderr)
        return subprocess.CompletedProcess(args, rc, stdout, stderr)

    def _dispatch(self, args):
        if args[0] == 'api':
            method = 'GET'
            fields = {}
            rest = list(args[1:])
            endpoint = None
            index = 0
            while index < len(rest):
                token = rest[index]
                if token == '-X':
                    method = rest[index + 1]
                    index += 2
                elif token in ('-f', '-F'):
                    kind, assignment = token, rest[index + 1]
                    key, _, value = assignment.partition('=')
                    if kind == '-F' and value.startswith('@'):
                        value = Path(value[1:]).read_text()
                    fields[key] = value
                    index += 2
                else:
                    endpoint = token
                    index += 1
            path = endpoint.split('?', 1)[0]
            m = re.fullmatch(r'repos/([^/]+/[^/]+)/releases/(\d+)/assets', path)
            if m:
                rel_id = int(m.group(2))
                return 0, json.dumps([{'id': aid, 'name': name}
                                      for name, (aid, _) in self.assets.get(rel_id, {}).items()]), ''
            m = re.fullmatch(r'repos/([^/]+/[^/]+)/releases/assets/(\d+)', path)
            if m and method == 'DELETE':
                aid = int(m.group(2))
                for assets in self.assets.values():
                    for name, pair in list(assets.items()):
                        if pair[0] == aid:
                            self.mutations.append(('delete_asset', name))
                            del assets[name]
                return 0, '{}', ''
            m = re.fullmatch(r'repos/([^/]+/[^/]+)/releases', path)
            if m and method == 'GET':
                # Drafts are visible only through the release list endpoint.
                return 0, json.dumps(list(self.releases.values())), ''
            m = re.fullmatch(r'repos/([^/]+/[^/]+)/releases/(\d+)', path)
            if m:
                rel_id = int(m.group(2))
                rel = self.releases.get(rel_id)
                if rel and method == 'PATCH':
                    if 'tag_name' not in fields:
                        # Real GitHub rewrites a draft's tag_name to its untagged
                        # slug when PATCH omits tag_name; tag-based lookups break.
                        rel['tag_name'] = 'untagged-' + hashlib.sha256(str(rel_id).encode()).hexdigest()[:20]
                    else:
                        rel['tag_name'] = fields['tag_name']
                    if 'body' in fields:
                        self.notes[rel_id] = fields['body']
                    self.mutations.append(('edit', tuple(sorted(fields))))
                    return 0, json.dumps(rel), ''
                return (0, json.dumps(rel), '') if rel else (1, '', 'HTTP 404')
            if path.endswith('/commits/main'):
                return 0, json.dumps({'sha': self.main_sha}), ''
            m = re.fullmatch(r'repos/([^/]+/[^/]+)/commits/([^/]+)', path)
            if m:
                tag = m.group(2)
                if tag in self.tags:
                    return 0, json.dumps({'sha': self.tags[tag]}), ''
                return self._not_found().returncode, '', 'HTTP 404'
            m = re.fullmatch(r'repos/([^/]+/[^/]+)/git/ref/tags/([^/]+)', path)
            if m:
                tag_full = path.split('/tags/', 1)[1]
                if tag_full in self.tags:
                    return 0, json.dumps({'ref': 'refs/tags/' + tag_full, 'object': {'sha': self.tags[tag_full]}}), ''
                return self._not_found().returncode, '', 'HTTP 404'
            m = re.fullmatch(r'repos/([^/]+/[^/]+)/releases/tags/([^/]+)', path)
            if m:
                tag_full = path.split('/tags/', 1)[1]
                rel = self._find_release(tag_full)
                if rel and rel.get('draft') is True:
                    # Draft releases are not addressable by tag through the API.
                    return self._not_found().returncode, '', 'HTTP 404'
                if rel:
                    return 0, json.dumps(rel), ''
                return self._not_found().returncode, '', 'HTTP 404'
            return 1, '', 'HTTP 500 unhandled api path ' + path

        if args[0] == 'release':
            sub = args[1]
            tag = args[2]
            if sub == 'create':
                sha = args[args.index('--target') + 1]
                notes_file = Path(args[args.index('--notes-file') + 1])
                self.mutations.append(('create', tag, sha))
                rel_id = self._rid()
                # Creating a draft does not create a git tag ref; the tag is
                # only created when the draft is published.
                self.releases[rel_id] = {'id': rel_id, 'tag_name': tag, 'name': tag, 'draft': True,
                                         'target_commitish': sha,
                                         'html_url': f'https://example.invalid/releases/tag/untagged-{rel_id}'}
                self.assets[rel_id] = {}
                self.notes[rel_id] = notes_file.read_text()
                return 0, '', ''
            rel = self._find_release(tag)
            if rel is None:
                return 1, '', 'release not found (HTTP 404)'
            rel_id = rel['id']
            if sub == 'upload':
                if '--clobber' not in args:
                    return 1, '', 'expected --clobber'
                paths = [Path(a) for a in args[args.index('--clobber') + 1:]]
                assert paths and all(path.is_file() for path in paths), paths
                self.mutations.append(('upload', len(paths)))
                for index, path in enumerate(paths):
                    data = path.read_bytes()
                    if self.corrupt_upload and index == 0:
                        data += b'corrupted'
                    self.assets[rel_id][path.name] = (self._rid(), data)
                return 0, '', ''
            if sub == 'edit':
                # Ubuntu's gh 2.4.0 has no `gh release edit`; notes must be
                # updated through PATCH /releases/{id} (with explicit tag_name).
                return 1, '', 'unknown command "edit" for "gh release"'
            if sub == 'download':
                self.mutations.append(('download', tag))
                dest = Path(args[args.index('--dir') + 1])
                for name, (_, data) in self.assets[rel_id].items():
                    (dest / name).write_bytes(data + (b'x' if self.corrupt_download else b''))
                return 0, '', ''
        return 1, '', 'unhandled gh command ' + ' '.join(args)


class DraftSyncTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.out = write_prepared_fixture(Path(self.tmp.name) / 'candidate', SHA, '0.2.0')
        self.fake = FakeGitHub(SHA, '0.2.0')

    def run_sync(self, allow_create=True):
        with patch('publish_release.gh', side_effect=self.fake.gh):
            return publish_release.sync_draft_release('21Z121Z1/LibLivePhoto', '0.2.0', SHA,
                                                      self.out, allow_create=allow_create)

    def test_create_draft_and_verify_uploaded_bytes_without_publishing(self):
        receipt = self.run_sync()
        self.assertTrue(receipt['draft'])
        self.assertFalse(receipt['published'])
        self.assertEqual(len(self.fake.releases), 1)
        rel = next(iter(self.fake.releases.values()))
        self.assertTrue(rel['draft'])
        local_files = {p.name for p in (self.out / 'assets').iterdir()}
        self.assertEqual(set(self.fake.assets[rel['id']]), local_files)
        self.assertTrue((self.out / 'draft-verification.json').is_file())
        self.assertFalse(any('--draft=false' in arg for cmd in self.fake.commands for arg in cmd))

    def test_recover_existing_draft_cleans_extra_assets_without_recreating(self):
        self.run_sync(allow_create=True)
        rel = next(iter(self.fake.releases.values()))
        self.fake.assets[rel['id']]['stale-extra.txt'] = (999, b'stale')
        self.fake.mutations.clear()
        self.fake.commands.clear()
        receipt = self.run_sync(allow_create=False)
        self.assertTrue(receipt['draft'])
        self.assertNotIn('stale-extra.txt', self.fake.assets[rel['id']])
        self.assertFalse(any(m[0] == 'create' for m in self.fake.mutations))

    def test_registry_mode_never_creates_missing_draft(self):
        with self.assertRaises(RuntimeError):
            self.run_sync(allow_create=False)
        self.assertEqual(self.fake.mutations, [])
        self.assertEqual(self.fake.releases, {})

    def test_never_touches_non_draft_release(self):
        rel_id = 10
        self.fake.tags['v0.2.0'] = SHA
        self.fake.releases[rel_id] = {'id': rel_id, 'tag_name': 'v0.2.0', 'draft': False}
        with self.assertRaises(RuntimeError):
            self.run_sync(allow_create=True)
        self.assertEqual(self.fake.mutations, [])

    def test_refuses_draft_whose_tag_name_was_normalized_to_untagged(self):
        self.run_sync(allow_create=True)
        rel = next(iter(self.fake.releases.values()))
        self.fake.gh('api', '-X', 'PATCH', f'repos/21Z121Z1/LibLivePhoto/releases/{rel["id"]}',
                     '-f', 'body=stale')
        self.assertTrue(rel['tag_name'].startswith('untagged-'))
        with self.assertRaises(RuntimeError):
            self.run_sync(allow_create=True)
        self.assertEqual(len(self.fake.releases), 1)

    def test_refuses_orphan_tag_at_other_commit_and_wrong_manifest_identity(self):
        self.fake.tags['v0.2.0'] = 'b' * 40
        with self.assertRaises(RuntimeError):
            self.run_sync(allow_create=True)
        self.assertEqual(self.fake.mutations, [])
        self.fake.tags.clear()

        bad_dir = Path(self.tmp.name) / 'bad'
        write_prepared_fixture(bad_dir, SHA, '0.2.0', manifest_sha='c' * 40)
        with self.assertRaises(RuntimeError):
            with patch('publish_release.gh', side_effect=self.fake.gh):
                publish_release.sync_draft_release('21Z121Z1/LibLivePhoto', '0.2.0', SHA, bad_dir)
        self.assertEqual(self.fake.mutations, [])

    def test_refuses_when_main_moves_or_assets_missing_workflow_receipt(self):
        self.fake.main_sha = 'd' * 40
        with self.assertRaises(RuntimeError):
            self.run_sync()
        self.assertEqual(self.fake.mutations, [])

        missing_run = {name: 'url' for name in WORKFLOWS[:-1]}
        bad_dir = Path(self.tmp.name) / 'partial-runs'
        write_prepared_fixture(bad_dir, SHA, '0.2.0', runs=missing_run)
        with self.assertRaises(RuntimeError):
            with patch('publish_release.gh', side_effect=self.fake.gh):
                publish_release.sync_draft_release('21Z121Z1/LibLivePhoto', '0.2.0', SHA, bad_dir)
        self.assertEqual(self.fake.mutations, [])

    def test_corrupt_upload_or_download_keeps_release_draft_and_fails(self):
        for attr in ('corrupt_upload', 'corrupt_download'):
            with self.subTest(attr=attr):
                fake = FakeGitHub(SHA, '0.2.0')
                setattr(fake, attr, True)
                with patch('publish_release.gh', side_effect=fake.gh):
                    with self.assertRaises(RuntimeError):
                        publish_release.sync_draft_release('21Z121Z1/LibLivePhoto', '0.2.0', SHA, self.out)
                self.assertTrue(all(r['draft'] for r in fake.releases.values()))


class PreparedAssetsTests(unittest.TestCase):
    def test_exact_inventory_and_sidecars_enforced(self):
        with tempfile.TemporaryDirectory() as tmp:
            out = write_prepared_fixture(Path(tmp), SHA, '0.2.0')
            assets = out / 'assets'
            verify_prepared_assets_local(assets, '0.2.0')
            (assets / 'unexpected.txt').write_text('extra')
            with self.assertRaises(RuntimeError):
                verify_prepared_assets_local(assets, '0.2.0')
            (assets / 'unexpected.txt').unlink()
            sample = next(p for p in assets.iterdir() if p.name.endswith('.crate'))
            sidecar = assets / (sample.name + '.sha256')
            saved = sidecar.read_text()
            sidecar.write_text('0' * 64 + '  ' + sample.name + '\n')
            with self.assertRaises(RuntimeError):
                verify_prepared_assets_local(assets, '0.2.0')
            sidecar.write_text(saved)
            sample.write_bytes(b'tampered')
            with self.assertRaises(RuntimeError):
                verify_prepared_assets_local(assets, '0.2.0')

    def test_ios_zip_packaging_is_reproducible_across_mtimes(self):
        with tempfile.TemporaryDirectory() as tmp:
            framework = Path(tmp) / 'LibLivePhotoCore.xcframework'
            (framework / 'ios-arm64').mkdir(parents=True)
            (framework / 'Info.plist').write_text('plist')
            (framework / 'ios-arm64' / 'binary').write_bytes(b'\x00' * 64)
            first = Path(tmp) / 'first.zip'
            prepare_release.deterministic_zip(framework, framework.name, first)
            for path in sorted(framework.rglob('*')):
                os.utime(path, (1_900_000_000, 1_900_000_000))
            second = Path(tmp) / 'second.zip'
            prepare_release.deterministic_zip(framework, framework.name, second)
            self.assertEqual(hashlib.sha256(first.read_bytes()).hexdigest(),
                             hashlib.sha256(second.read_bytes()).hexdigest())
            with zipfile.ZipFile(first) as archive:
                self.assertEqual(archive.namelist(), ['LibLivePhotoCore.xcframework/Info.plist',
                                                      'LibLivePhotoCore.xcframework/ios-arm64/binary'])
                self.assertTrue(all(info.date_time == (1980, 1, 1, 0, 0, 0) for info in archive.infolist()))


class CratePublishTests(unittest.TestCase):
    def setUp(self):
        self.crates = publish_release.workspace_crates()
        self.version = '0.9.1'
        self.bytes = {c['name']: f"bytes-of-{c['name']}".encode() for c in self.crates}
        self.expected_hashes = {f"{n}-{self.version}.crate": hashlib.sha256(b).hexdigest()
                                for n, b in self.bytes.items()}
        self.api_base = 'https://registry.example.test/api/v1'
        self.published = {}
        self.publish_calls = []
        self.runner_plan = {}
        self.preflight_calls = []

    def fetch(self, url):
        prefix = self.api_base.rstrip('/')
        self.assertTrue(url.startswith(prefix), url)
        rest = url[len(prefix):]
        if rest.endswith('/download'):
            m = re.fullmatch(r'/crates/([^/]+)/([^/]+)/download', rest)
            key = m.group(1)
            if key not in self.published:
                raise publish_release.RegistryNotFound(url)
            return self.published[key]
        m = re.fullmatch(r'/crates/([^/]+)/([^/]+)', rest)
        key, ver = m.group(1), m.group(2)
        if key not in self.published:
            raise publish_release.RegistryNotFound(url)
        checksum = hashlib.sha256(self.published[key]).hexdigest()
        return json.dumps({'version': {'num': ver, 'yanked': False, 'checksum': checksum}}).encode()

    def preflight(self, version, crates, expected_hashes):
        self.preflight_calls.append((version, len(crates)))

    def runner(self, cmd, **kwargs):
        name = cmd[cmd.index('-p') + 1]
        self.publish_calls.append(name)
        behaviour = self.runner_plan.get(name)
        if behaviour:
            result = behaviour(name)
            if result is not None:
                return result
        self.published[name] = self.bytes[name]
        return subprocess.CompletedProcess(cmd, 0, '', '')

    def run_publish(self, upload=True, index_timeout=60):
        return publish_release.publish_crates(
            self.crates, self.version, self.expected_hashes, upload=upload,
            api_base=self.api_base, index_timeout=index_timeout, sleep=lambda _: None,
            fetch=self.fetch, runner=self.runner, preflight_fn=self.preflight)

    def test_workspace_crates_topological_and_complete(self):
        names = [c['name'] for c in self.crates]
        self.assertEqual(len(names), 6)
        self.assertEqual(len(set(names)), 6)
        position = {name: i for i, name in enumerate(names)}
        self.assertGreaterEqual(sum(len(c['deps']) for c in self.crates), 5)
        for crate in self.crates:
            self.assertIsInstance(crate['deps'], set)
            for dep in crate['deps']:
                if dep in position:
                    self.assertLess(position[dep], position[crate['name']])
        # Non-publishable tools/xtask is not a member and must not appear.
        self.assertNotIn('xtask', names)

    def test_dry_run_never_uploads_and_reports_not_attempted_or_partial(self):
        summary = self.run_publish(upload=False)
        self.assertEqual(summary['status'], 'not_attempted')
        self.assertEqual(self.publish_calls, [])
        self.assertEqual(self.preflight_calls, [])

        first = self.crates[0]['name']
        self.published[first] = self.bytes[first]
        summary = self.run_publish(upload=False)
        self.assertEqual(summary['status'], 'partial')
        self.assertEqual(self.publish_calls, [])
        self.assertEqual(summary['crates'][0]['action'], 'skipped_already_present')

    def test_partial_failure_then_rerun_skips_matching_published_crates(self):
        third = self.crates[2]['name']
        state = {'failed_once': False}

        def fail_third(name):
            if not state['failed_once']:
                state['failed_once'] = True
                return subprocess.CompletedProcess([], 1, '', 'error: package verification failed')
            return None

        self.runner_plan[third] = fail_third
        with self.assertRaises(RuntimeError):
            self.run_publish(upload=True)
        first_two = [c['name'] for c in self.crates[:2]]
        self.assertEqual(self.publish_calls, first_two + [third])
        self.assertEqual(set(self.published), set(first_two))

        self.publish_calls.clear()
        self.preflight_calls.clear()
        summary = self.run_publish(upload=True)
        self.assertEqual(summary['status'], 'all_present')
        self.assertEqual(summary['crates'][0]['action'], 'skipped_already_present')
        self.assertEqual(summary['crates'][1]['action'], 'skipped_already_present')
        self.assertEqual(self.publish_calls, [c['name'] for c in self.crates[2:]])
        self.assertEqual(len(self.preflight_calls), 1)

    def test_retryable_index_lag_retries_only_missing_crate(self):
        target = self.crates[1]['name']
        calls = {'count': 0}
        sleeps = []

        def lag_once(name):
            calls['count'] += 1
            if calls['count'] == 1:
                return subprocess.CompletedProcess([], 1, '', 'error: no matching package named `liblivephoto-format` found')
            return None

        self.runner_plan[target] = lag_once
        summary = publish_release.publish_crates(
            self.crates, self.version, self.expected_hashes, upload=True,
            api_base=self.api_base, sleep=sleeps.append, monotonic=lambda: 0,
            fetch=self.fetch, runner=self.runner, preflight_fn=self.preflight)
        self.assertEqual(summary['status'], 'all_present')
        self.assertEqual(calls['count'], 2)
        self.assertTrue(sleeps)
        self.assertEqual(summary['crates'][1]['attempts'], 2)
        self.assertEqual(len(self.publish_calls), len(self.crates) + 1)

    def test_http_500_failure_is_never_retried(self):
        target = self.crates[0]['name']
        calls = {'count': 0}
        sleeps = []

        def http_500(name):
            calls['count'] += 1
            return subprocess.CompletedProcess(
                [], 101, '',
                'error: failed to publish to registry: status 500 Internal Server Error')

        self.runner_plan[target] = http_500
        with self.assertRaises(RuntimeError):
            publish_release.publish_crates(
                self.crates, self.version, self.expected_hashes, upload=True,
                api_base=self.api_base, sleep=sleeps.append, monotonic=lambda: 0.0,
                fetch=self.fetch, runner=self.runner, preflight_fn=self.preflight)
        self.assertEqual(calls['count'], 1)
        self.assertEqual(sleeps, [])
        self.assertEqual(self.publish_calls, [target])
        self.assertEqual(self.published, {})

    def test_persistent_retryable_error_respects_index_timeout_deadline(self):
        target = self.crates[0]['name']
        calls = {'count': 0}
        clock = [0.0]

        def always_missing_dep(name):
            calls['count'] += 1
            return subprocess.CompletedProcess(
                [], 101, '',
                'error: no matching package named `liblivephoto-format` found')

        def fake_sleep(seconds):
            self.assertGreater(seconds, 0)
            clock[0] += seconds

        self.runner_plan[target] = always_missing_dep
        with self.assertRaises(RuntimeError):
            publish_release.publish_crates(
                self.crates, self.version, self.expected_hashes, upload=True,
                api_base=self.api_base, index_timeout=10, sleep=fake_sleep,
                monotonic=lambda: clock[0], fetch=self.fetch, runner=self.runner,
                preflight_fn=self.preflight)
        self.assertEqual(calls['count'], 3)
        self.assertLessEqual(clock[0], 10.0)
        self.assertEqual(self.publish_calls, [target, target, target])

    def test_post_publish_index_timeout_does_not_reupload_blindly(self):
        target = self.crates[0]['name']
        calls = {'count': 0}
        clock = [0.0]

        def success_without_index_visibility(name):
            calls['count'] += 1
            return subprocess.CompletedProcess([], 0, 'uploaded', '')

        def fake_sleep(seconds):
            clock[0] += seconds

        self.runner_plan[target] = success_without_index_visibility
        with self.assertRaises(TimeoutError) as ctx:
            publish_release.publish_crates(
                self.crates, self.version, self.expected_hashes, upload=True,
                api_base=self.api_base, index_timeout=12, sleep=fake_sleep,
                monotonic=lambda: clock[0], fetch=self.fetch, runner=self.runner,
                preflight_fn=self.preflight)
        self.assertIn('not visible in registry', str(ctx.exception))
        self.assertIn('idempotent', str(ctx.exception))
        self.assertEqual(calls['count'], 1)
        self.assertAlmostEqual(clock[0], 12.0)
        self.assertEqual(self.publish_calls, [target])

    def test_ambiguous_upload_timeout_does_not_double_publish(self):
        target = self.crates[0]['name']
        calls = {'count': 0}

        def upload_then_timeout(name):
            calls['count'] += 1
            self.published[name] = self.bytes[name]
            return subprocess.CompletedProcess([], 1, '', 'error: upload request timed out')

        self.runner_plan[target] = upload_then_timeout
        summary = self.run_publish(upload=True)
        self.assertEqual(summary['status'], 'all_present')
        self.assertEqual(calls['count'], 1)

    def test_registry_checksum_mismatch_or_yanked_blocks_uploads(self):
        second = self.crates[1]['name']
        self.published[self.crates[0]['name']] = self.bytes[self.crates[0]['name']]
        self.published[second] = b'foreign-tarball-bytes'
        with self.assertRaises(RuntimeError):
            self.run_publish(upload=True)
        self.assertEqual(self.publish_calls, [])
        self.assertEqual(len(self.preflight_calls), 1)

        # Also reject mismatch even when upload is disabled (status check is not blind).
        with self.assertRaises(RuntimeError):
            self.run_publish(upload=False)

    def test_preflight_hash_mismatch_blocks_every_upload(self):
        def bad_preflight(version, crates, expected_hashes):
            raise RuntimeError('local preflight archive differs from CI-verified archive hash')

        with self.assertRaises(RuntimeError):
            publish_release.publish_crates(
                self.crates, self.version, self.expected_hashes, upload=True,
                api_base=self.api_base, sleep=lambda _: None, fetch=self.fetch,
                runner=self.runner, preflight_fn=bad_preflight)
        self.assertEqual(self.publish_calls, [])
        self.assertEqual(self.published, {})

    def test_preflight_packaged_hashes_real_function_checks_archive_bytes(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)

            def fake_runner(cmd, **kwargs):
                target_dir = Path(cmd[cmd.index('--target-dir') + 1])
                (target_dir / 'package').mkdir(parents=True, exist_ok=True)
                for crate in self.crates:
                    archive = target_dir / 'package' / f"{crate['name']}-{self.version}.crate"
                    archive.write_bytes(self.bytes[crate['name']])
                return subprocess.CompletedProcess(cmd, 0, '', '')

            hashes = publish_release.preflight_packaged_hashes(
                self.version, self.crates, self.expected_hashes, runner=fake_runner, root=root)
            self.assertEqual(hashes, self.expected_hashes)

            wrong = dict(self.expected_hashes)
            wrong[next(iter(wrong))] = '0' * 64
            with self.assertRaises(RuntimeError):
                publish_release.preflight_packaged_hashes(
                    self.version, self.crates, wrong, runner=fake_runner, root=root)

    def test_main_rejects_non_loopback_custom_registry(self):
        argv = ['publish_release.py', '--mode', 'registry', '--sha', SHA, '--version', '0.2.0',
                '--registry-api-base', 'https://registry.attacker.example/api/v1']
        with patch.object(sys, 'argv', argv):
            with self.assertRaises(RuntimeError):
                publish_release.main()

    def test_update_local_registry_status_is_idempotent_and_self_consistent(self):
        with tempfile.TemporaryDirectory() as tmp:
            out = write_prepared_fixture(Path(tmp), SHA, '0.2.0')
            summary = {'upload_attempted': False, 'status': 'not_attempted',
                       'crates': [{'name': c['name'], 'version': '0.2.0', 'action': 'missing_dry_run'} for c in self.crates]}
            for status in ('not_attempted', 'not_attempted'):
                publish_release.update_local_registry_status(out, '0.2.0', SHA, status, summary, None)
                verify_prepared_assets_local(out / 'assets', '0.2.0')
            notes = (out / 'notes.md').read_text()
            self.assertEqual(notes.count(publish_release.DISTRIBUTION_HEADING), 1)
            self.assertIn('本次未尝试注册表上传', notes)

            good_receipt = {'status': 'published_and_verified', 'external_rust_consumer': 'passed'}
            ok_summary = {'upload_attempted': True, 'status': 'all_present',
                          'crates': [{'name': c['name'], 'version': '0.2.0', 'action': 'published'} for c in self.crates]}
            publish_release.update_local_registry_status(out, '0.2.0', SHA, 'published_and_verified',
                                                         ok_summary, good_receipt)
            verify_prepared_assets_local(out / 'assets', '0.2.0')
            self.assertTrue((out / 'assets/registry-verification.json').is_file())
            # A subsequent non-passing status must remove the stale passing receipt.
            publish_release.update_local_registry_status(out, '0.2.0', SHA, 'partial', summary, None)
            verify_prepared_assets_local(out / 'assets', '0.2.0')
            self.assertFalse((out / 'assets/registry-verification.json').exists())

    def test_update_local_registry_status_accepts_preexisting_verify_receipt(self):
        # verify_registry.py writes assets/registry-verification.json before the
        # manifest lists it; the first inventory check must not reject it.
        with tempfile.TemporaryDirectory() as tmp:
            out = write_prepared_fixture(Path(tmp), SHA, '0.2.0')
            verify_receipt = {'status': 'published_and_verified', 'external_rust_consumer': 'passed'}
            (out / 'assets/registry-verification.json').write_text(json.dumps(verify_receipt))
            ok_summary = {'upload_attempted': True, 'status': 'all_present',
                          'crates': [{'name': c['name'], 'version': '0.2.0', 'action': 'published'} for c in self.crates]}
            publish_release.update_local_registry_status(out, '0.2.0', SHA, 'published_and_verified',
                                                         ok_summary, verify_receipt)
            verify_prepared_assets_local(out / 'assets', '0.2.0')
            self.assertEqual(json.loads((out / 'assets/registry-verification.json').read_text()), verify_receipt)
            self.assertFalse(list((out / 'assets').glob('.*.staged')))
            # A non-passing status must discard a pre-existing passing receipt too.
            (out / 'assets/registry-verification.json').write_text(json.dumps(verify_receipt))
            (out / 'assets/registry-verification.json.sha256').unlink()
            publish_release.update_local_registry_status(out, '0.2.0', SHA, 'partial', ok_summary, None)
            verify_prepared_assets_local(out / 'assets', '0.2.0')
            self.assertFalse((out / 'assets/registry-verification.json').exists())
            self.assertFalse(list((out / 'assets').glob('.*.staged')))

    def test_main_without_upload_crates_is_pure_read_only(self):
        argv = ['publish_release.py', '--mode', 'registry', '--sha', SHA, '--version', '0.2.0']
        summary = {'upload_attempted': False, 'status': 'not_attempted', 'crates': []}
        identity = {'implementation_sha': SHA, 'version': '0.2.0', 'working_tree_clean': True}
        manifest = {'version': '0.2.0', 'implementation_sha': SHA,
                    'assets': {f"{c['name']}-0.2.0.crate": '0' * 64 for c in self.crates}}
        with patch.object(sys, 'argv', argv), \
                patch.dict(os.environ, {'GITHUB_REF': 'refs/heads/main'}), \
                patch('publish_release.workspace_crates', return_value=[{**c, 'version': '0.2.0'} for c in self.crates]), \
                patch('publish_release.verify_prepared_assets_local', return_value=manifest), \
                patch('publish_release.source_identity', return_value=identity), \
                patch('publish_release.api_json', return_value={'sha': SHA}), \
                patch('publish_release.require_draft_release', return_value={'draft': True}), \
                patch('publish_release.publish_crates', return_value=summary), \
                patch('publish_release.update_local_registry_status') as update_status, \
                patch('publish_release.sync_draft_release') as sync_draft, \
                patch('publish_release.subprocess.run') as sub_run:
            publish_release.main()
            update_status.assert_not_called()
            sync_draft.assert_not_called()
            sub_run.assert_not_called()


if __name__ == '__main__':
    unittest.main()
