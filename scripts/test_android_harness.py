#!/usr/bin/env python3
"""Harness fault injection only; these tests never claim Android execution."""
import contextlib
import io
import json
import os
import re
import subprocess
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path
from unittest.mock import patch
import test_android as harness
import build_android as builder


def result(stdout='', stderr='', code=0, timeout=False):
    return {'returncode': code, 'stdout': stdout, 'stderr': stderr, 'timed_out': timeout}


class InstalledSdk(unittest.TestCase):
    def compile_command(self, root, installed, with_stubs):
        sdk = root / 'sdk'
        tools = sdk / 'build-tools/35.0.0'
        ndk = sdk / 'ndk/27.0.0'
        for name, complete in installed:
            platform = sdk / 'platforms' / name
            platform.mkdir(parents=True)
            (platform / 'android.jar').touch()
            if complete:
                (platform / 'framework.aidl').touch()
        tools.mkdir(parents=True)
        (ndk / 'toolchains/llvm/prebuilt/linux-x86_64').mkdir(parents=True)
        for executable in ['aapt2', 'aidl']:
            (tools / executable).touch()
        if with_stubs:
            (tools / 'core-lambda-stubs.jar').touch()

        class FirstCompilerInvocation(Exception):
            pass

        argv = ['build_android.py', '--sdk', str(sdk), '--ndk', str(ndk)]
        with patch.object(builder, 'ROOT', root), patch.object(sys, 'argv', argv):
            with patch.object(builder, 'run', side_effect=FirstCompilerInvocation) as run:
                if with_stubs:
                    with self.assertRaises(FirstCompilerInvocation):
                        builder.main()
                    run.assert_called_once()
                    command = list(map(str, run.call_args.args[0]))
                    self.assertIn('com.sun.tools.javac.Main', command)
                    return command[command.index('-bootclasspath') + 1].split(os.pathsep)
                with self.assertRaisesRegex(RuntimeError, 'missing SDK core lambda compile stubs'):
                    builder.main()
                run.assert_not_called()

    def test_sdk_platform_selection_ignores_previews_and_incomplete_installs(self):
        for api in [28, 35, 42]:
            with self.subTest(api=api), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                installed = [(f'android-{api + 5}-preview', True), (f'android-{api + 1}', False),
                             (f'android-{api}', True), (f'android-{api - 1}', True)]
                classpath = self.compile_command(root, installed, True)
                self.assertEqual(Path(classpath[0]).parent.name, f'android-{api}')

    def test_sdk_lambda_stubs_are_required_and_join_the_compiler_boot_classpath(self):
        for with_stubs in [False, True]:
            with self.subTest(with_stubs=with_stubs), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                classpath = self.compile_command(root, [('android-35', True)], with_stubs)
                if with_stubs:
                    self.assertEqual(list(map(lambda name: Path(name).name, classpath)),
                                     ['android.jar', 'core-lambda-stubs.jar'])

    def test_sdkmanager_path_comes_from_installed_tools(self):
        workflow = Path(__file__).resolve().parents[1] / '.github/workflows/android.yml'
        block = re.search(r"python3 - <<'PY'\n(.*?)^          PY$", workflow.read_text(), re.M | re.S)
        self.assertIsNotNone(block)
        for installs, selected in [(['13.0'], '13.0'), (['13.0', 'latest'], 'latest'), ([], None)]:
            with self.subTest(installs=installs), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                for version in installs:
                    manager = root / 'cmdline-tools' / version / 'bin/sdkmanager'
                    manager.parent.mkdir(parents=True)
                    manager.touch()
                paths = root / 'job-path'
                run = subprocess.run([sys.executable, '-c', textwrap.dedent(block.group(1))],
                                     env={**os.environ, 'ANDROID_HOME': str(root), 'GITHUB_PATH': str(paths)},
                                     text=True, capture_output=True, timeout=10)
                if selected is None:
                    self.assertNotEqual(run.returncode, 0)
                    self.assertIn('installed SDK has no sdkmanager', run.stderr)
                    self.assertFalse(paths.exists())
                else:
                    self.assertEqual(run.returncode, 0, run.stderr)
                    self.assertEqual(paths.read_text().splitlines(), [str(root / 'cmdline-tools' / selected / 'bin'),
                                                                     str(root / 'platform-tools'), str(root / 'emulator')])

    def test_avd_directories_are_owned_by_the_job(self):
        workflow = Path(__file__).resolve().parents[1] / '.github/workflows/android.yml'
        block = re.search(r'^          export ANDROID_USER_HOME=[^\n]*\n'
                          r'(?:^          export ANDROID_[A-Z_]+=[^\n]*\n)*'
                          r'^          mkdir -p [^\n]*$',
                          workflow.read_text(), re.S | re.M)
        self.assertIsNotNone(block)
        report = '''printf '%s\n' "$ANDROID_USER_HOME" "$ANDROID_EMULATOR_HOME" "$ANDROID_AVD_HOME"'''
        with tempfile.TemporaryDirectory() as tmp:
            for name in ['runner', 'another runner']:
                with self.subTest(directory=name):
                    root = Path(tmp) / name
                    run = subprocess.run(['bash', '-e', '-c', textwrap.dedent(block.group(0)) + '\n' + report],
                                         env={**os.environ, 'RUNNER_TEMP': str(root)},
                                         text=True, capture_output=True, check=True, timeout=10)
                    user, emulator, avd = map(Path, run.stdout.splitlines())
                    self.assertEqual(user, emulator)
                    self.assertNotEqual(user, avd)
                    for directory in [user, avd]:
                        self.assertEqual(directory.parent, root)
                        self.assertTrue(directory.is_dir())


class Readiness(unittest.TestCase):
    def readiness(self, listings, service_ready=True, limit=4):
        calls = []
        now = [0]

        class Fake:
            def command(self, tail, timeout):
                calls.append(tail)
                if tail[1:3] == ['pm', 'list']:
                    return listings.pop(0) if len(listings) > 1 else listings[0]
                if tail[1] == 'getprop':
                    return result('1\n')
                return result('Service ' + tail[-1] + (': found\n' if service_ready else ': not found\n'))

        def sleep(seconds):
            now[0] += seconds

        error = None
        attempts = None
        try:
            attempts = harness.wait_ready(Fake(), timeout=10, max_attempts=limit,
                                          clock=lambda: now[0], sleep=sleep)
        except RuntimeError as caught:
            error = caught
        return calls, now[0], attempts, error

    def test_exit_224_cannot_prove_absence_but_later_clean_success_can(self):
        calls, _, attempts, error = self.readiness([result('partial\n', 'Broken pipe', 224), result()])
        self.assertIsNone(error)
        self.assertEqual(len(attempts), 2)
        self.assertEqual(attempts[0][-1]['stderr'], 'Broken pipe')
        self.assertFalse(any(call[0] == 'install' for call in calls))

    def test_permanent_failure_is_bounded_and_never_installs(self):
        calls, elapsed, attempts, error = self.readiness([result(code=224)], limit=3)
        self.assertIsNone(attempts)
        self.assertRegex(str(error), 'bounded readiness')
        self.assertLessEqual(elapsed, 10)
        self.assertEqual(sum(call[1:3] == ['pm', 'list'] for call in calls), 3)
        self.assertFalse(any(call[0] == 'install' for call in calls))

    def test_boot_completed_does_not_substitute_for_system_services(self):
        calls, _, _, error = self.readiness([result()], service_ready=False)
        self.assertIsInstance(error, RuntimeError)
        self.assertFalse(any(call[1:3] == ['pm', 'list'] for call in calls))

    def test_only_clean_package_listing_can_prove_absence(self):
        for response in [result('Error: package service unavailable\n'), result(stderr='error'),
                         result(timeout=True), result(code=224), result('\n')]:
            self.assertIsNone(harness.package_listing(response))
        self.assertEqual(harness.package_listing(result()), [])
        self.assertEqual(harness.package_listing(result('package:org.example.other\n')), ['org.example.other'])

    def test_preexisting_package_is_refused_without_retry_or_mutation(self):
        calls, _, _, error = self.readiness([result('package:' + harness.PACKAGE + '\n')])
        self.assertRegex(str(error), 'refusing to overwrite')
        self.assertEqual(len(calls), 4)

    def test_timeout_and_exit_code_preserve_both_output_streams(self):
        with tempfile.TemporaryDirectory() as directory:
            adb = harness.Adb(['unit-adb'], Path(directory))
            responses = [subprocess.CompletedProcess([], 224, 'pm partial', 'Broken pipe'),
                         subprocess.TimeoutExpired([], 1, output=b'boot partial', stderr=b'timeout stderr')]
            with patch.object(harness.subprocess, 'run', side_effect=responses):
                with contextlib.redirect_stdout(io.StringIO()) as visible:
                    adb.command(['shell', 'pm'], timeout=1)
                    adb.command(['shell', 'getprop'], timeout=1)
                self.assertIn('ANDROID_HARNESS_ADB_FAILURE', visible.getvalue())
                self.assertIn('Broken pipe', visible.getvalue())
                self.assertIn('timeout stderr', visible.getvalue())
            lines = [json.loads(s) for s in (Path(directory) / 'adb-commands.jsonl').read_text().splitlines()]
            self.assertEqual(lines[0]['returncode'], 224)
            self.assertEqual(lines[0]['stdout'], 'pm partial')
            self.assertEqual(lines[0]['stderr'], 'Broken pipe')
            self.assertTrue(lines[1]['timed_out'])
            self.assertEqual(lines[1]['stderr'], 'timeout stderr')


class RuntimeGates(unittest.TestCase):
    def test_empty_filtered_log_still_captures_bounded_crash_and_package_exit_history(self):
        with tempfile.TemporaryDirectory() as directory:
            calls = []

            class Adb:
                out = Path(directory)

                def command(self, tail, timeout):
                    calls.append((tail, timeout))
                    if tail[:3] == ['logcat', '-b', 'crash']:
                        return result('x' * 30000 + 'synthetic native crash')
                    if 'exit-info' in tail:
                        return result('synthetic exit reason', 'unsupported-or-timeout', timeout=True)
                    return result()

            with contextlib.redirect_stdout(io.StringIO()) as output:
                harness.diagnostics(Adb())
            self.assertIn('ANDROID_HARNESS_CRASH_LOGCAT', output.getvalue())
            self.assertIn('synthetic native crash', output.getvalue())
            self.assertIn('unsupported-or-timeout', output.getvalue())
            self.assertLess(len((Path(directory) / 'logcat-crash.log').read_text()), 24100)
            self.assertIn('STDERR:', (Path(directory) / 'process-exit-info.log').read_text())
            self.assertIn((['shell', 'dumpsys', '-t', '8', 'activity', 'exit-info', harness.PACKAGE], 10), calls)
            self.assertTrue(all(command[0] in ['shell', 'logcat'] and timeout <= 20 for command, timeout in calls))

    def test_terminal_instrumentation_failure_cannot_be_masked_by_a_pass_marker(self):
        for suffix in ['INSTRUMENTATION_CODE: 0\n', '', 'INSTRUMENTATION_CODE: -1\nINSTRUMENTATION_CODE: 0\n']:
            with self.assertRaises(RuntimeError):
                harness.verify_scope('core', 'ANDROID_SERVICE_ACCEPTANCE passed; scope=core; assertions=20\n' + suffix)

    def scenario(self, readiness_failure=False, cleanup_failure=False, bad_scope=None, install_uncertain=False, crash_scope=None):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            old = root / 'android/build/acceptance-old'
            old.mkdir(parents=True)
            (old / 'runtime-receipt.json').write_text('{"result":"passed","old":true}')
            calls = []

            def command(adb, tail, timeout=20):
                calls.append(tail)
                if tail[0] == 'install':
                    return result(timeout=True) if install_uncertain else result('Success\n')
                if tail[0] == 'uninstall':
                    return result(code=1) if cleanup_failure else result('Success\n')
                if tail[1:3] == ['am', 'instrument']:
                    scope = tail[7]
                    if scope == crash_scope:
                        return result('INSTRUMENTATION_RESULT: shortMsg=Process crashed.\nINSTRUMENTATION_CODE: 0\n')
                    count = harness.SCOPES[scope] - int(scope == bad_scope)
                    syntax = ''.join('INSTRUMENTATION_STATUS: syntaxCase='+id+'\nINSTRUMENTATION_STATUS: syntaxManifestSha256='+harness.SYNTAX_MANIFEST_SHA256+'\n' for id in harness.SYNTAX_CASE_IDS) if scope=='syntax' else ''
                    if scope=='vendor':
                        syntax=''.join('INSTRUMENTATION_STATUS: vendorSuite='+suite+'\nINSTRUMENTATION_STATUS: vendorCase='+id+'\nINSTRUMENTATION_STATUS: vendorManifestSha256='+harness.SUITE_LOCKS[suite]['manifest_sha256']+'\n' for suite in ['vendor','vendor-selection'] for id in harness.SUITE_LOCKS[suite]['case_ids'])
                    return result(syntax+'ANDROID_SERVICE_ACCEPTANCE passed; scope=' + scope +
                                  '; assertions=' + str(count) + '\nINSTRUMENTATION_CODE: -1\n')
                return result('unit-fixture\n')

            error = None
            with patch.object(harness, 'ROOT', root), patch.object(harness.Adb, 'command', command), \
                    patch.object(harness.subprocess, 'check_output', return_value='unit-sha\n'), \
                    patch.object(harness, 'wait_ready', side_effect=RuntimeError('readiness failed') if readiness_failure else None, return_value=[[]]):
                try:
                    # Synthetic acceptance markers must never look like actual
                    # installed-service successes in the CI log.
                    with contextlib.redirect_stdout(io.StringIO()):
                        harness.main([])
                except RuntimeError as caught:
                    error = caught
            paths = list((root / 'android/build').glob('acceptance-*/runtime-receipt.json'))
            self.assertEqual(len(paths), 2)
            receipt = json.loads(next(p for p in paths if p.parent != old).read_text())
            self.assertEqual(json.loads((old / 'runtime-receipt.json').read_text())['old'], True)
            return receipt, calls, error

    def test_original_115_plus_41_vendor_assertions_and_cleanup_are_required(self):
        receipt, _, error = self.scenario()
        self.assertIsNone(error)
        self.assertEqual(receipt['result'], 'passed')
        self.assertEqual(receipt['completed_scopes'], list(harness.SCOPES))
        self.assertEqual(receipt['legacy_assertions'],115)
        self.assertEqual({k:v for k,v in harness.SCOPES.items() if k!='vendor'},{'core':20,'metadata':11,'lifecycle':16,'concurrency':18,'syntax':50})
        self.assertEqual(receipt['assertions'],156)
        self.assertTrue(receipt['owned_package_removed'])

    def test_total_count_cannot_substitute_for_individual_new_case_evidence(self):
        with self.assertRaisesRegex(RuntimeError,'all42 individual'):
            harness.verify_scope('syntax','ANDROID_SERVICE_ACCEPTANCE passed; scope=syntax; assertions=50\nINSTRUMENTATION_CODE: -1\n')

    def test_syntax_manifest_drift_cannot_produce_success(self):
        text=''.join('INSTRUMENTATION_STATUS: syntaxCase='+id+'\nINSTRUMENTATION_STATUS: syntaxManifestSha256=wrong\n' for id in harness.SYNTAX_CASE_IDS)
        with self.assertRaisesRegex(RuntimeError,'exact manifest SHA256'):
            harness.verify_scope('syntax',text+'ANDROID_SERVICE_ACCEPTANCE passed; scope=syntax; assertions=50\nINSTRUMENTATION_CODE: -1\n')

    def test_vendor_totals_without_individual_binder_cases_are_rejected(self):
        with self.assertRaisesRegex(RuntimeError,r'all13\+20 Binder'):
            harness.verify_scope('vendor','ANDROID_SERVICE_ACCEPTANCE passed; scope=vendor; assertions=41\nINSTRUMENTATION_CODE: -1\n')

    def test_vendor_order_digest_and_suite_identity_are_required(self):
        entries=[(suite,id,harness.SUITE_LOCKS[suite]['manifest_sha256']) for suite in ['vendor','vendor-selection'] for id in harness.SUITE_LOCKS[suite]['case_ids']]
        def transcript(rows):return ''.join('INSTRUMENTATION_STATUS: vendorSuite='+s+'\nINSTRUMENTATION_STATUS: vendorCase='+i+'\nINSTRUMENTATION_STATUS: vendorManifestSha256='+h+'\n' for s,i,h in rows)+'ANDROID_SERVICE_ACCEPTANCE passed; scope=vendor; assertions=41\nINSTRUMENTATION_CODE: -1\n'
        harness.verify_scope('vendor',transcript(entries))
        for changed in [entries[:-1],list(reversed(entries)),[entries[0]]+entries[:-1],[(s,i,'wrong') for s,i,h in entries],[('syntax',i,h) for s,i,h in entries]]:
            with self.assertRaisesRegex(RuntimeError,'locked manifest'):
                harness.verify_scope('vendor',transcript(changed))

    def test_preinstall_failure_has_receipt_and_diagnostics_without_mutation(self):
        receipt, calls, error = self.scenario(readiness_failure=True)
        self.assertIsInstance(error, RuntimeError)
        self.assertEqual(receipt['result'], 'failed')
        self.assertEqual(receipt['assertions'], 0)
        self.assertTrue(any(call[0] == 'logcat' for call in calls))
        self.assertFalse(any(call[0] in ['install', 'uninstall'] for call in calls))

    def test_partial_assertion_count_cannot_produce_success(self):
        receipt, _, error = self.scenario(bad_scope='metadata')
        self.assertIsInstance(error, RuntimeError)
        self.assertEqual(receipt['completed_scopes'], ['core'])
        self.assertEqual(receipt['result'], 'failed')

    def test_scope_process_death_keeps_service_and_exit_evidence_before_cleanup(self):
        receipt, calls, error = self.scenario(crash_scope='metadata')
        self.assertIsInstance(error, RuntimeError)
        self.assertEqual(receipt['completed_scopes'], ['core'])
        self.assertEqual(receipt['assertions'], 20)
        self.assertEqual(receipt['active_scope'], 'metadata')
        self.assertEqual(receipt['bind_deadline_seconds'], 20)
        self.assertEqual(receipt['ready_future_wait_deadline_seconds'], 20)
        self.assertTrue(receipt['ready_future_wait_starts_after_bind_returns'])
        self.assertTrue(receipt['synchronous_bind_bounded_by_scope_deadline'])
        self.assertEqual(receipt['result'], 'failed')
        uninstall = next(i for i, call in enumerate(calls) if call[0] == 'uninstall')
        exits = [i for i, call in enumerate(calls) if 'exit-info' in call]
        services = [i for i, call in enumerate(calls) if 'services' in call]
        self.assertGreaterEqual(len(exits), 3)
        self.assertEqual(len(services), 2)
        self.assertTrue(all(i < uninstall for i in exits + services))

    def test_cleanup_failure_does_not_leave_a_passed_receipt(self):
        receipt, _, error = self.scenario(cleanup_failure=True)
        self.assertIsInstance(error, RuntimeError)
        self.assertEqual(receipt['legacy_assertions'],115)
        self.assertEqual(receipt['assertions'],156)
        self.assertEqual(receipt['result'], 'failed')

    def test_uncertain_install_does_not_uninstall_an_unconfirmed_package(self):
        receipt, calls, error = self.scenario(install_uncertain=True)
        self.assertIsInstance(error, RuntimeError)
        self.assertTrue(receipt['installation_outcome_uncertain'])
        self.assertFalse(any(call[0] == 'uninstall' for call in calls))


if __name__ == '__main__':
    unittest.main()
