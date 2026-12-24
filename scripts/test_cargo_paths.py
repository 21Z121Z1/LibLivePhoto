#!/usr/bin/env python3
"""Verify package_native.cargo_target_dir agrees with Cargo under target overrides."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest import mock

from package_native import ROOT, cargo_target_dir


def cargo_metadata_target_dir(env):
    out = subprocess.check_output(
        ['cargo', 'metadata', '--locked', '--no-deps', '--format-version', '1'],
        cwd=ROOT, text=True, env=env)
    return Path(json.loads(out)['target_directory'])


class CargoTargetDirTests(unittest.TestCase):
    def run_with_env(self, override):
        with mock.patch.dict(os.environ, os.environ.copy(), clear=True):
            if override is None:
                os.environ.pop('CARGO_TARGET_DIR', None)
            else:
                os.environ['CARGO_TARGET_DIR'] = override
            env = os.environ.copy()
            expected = cargo_metadata_target_dir(env)
            actual = cargo_target_dir(ROOT)
        return actual, expected

    def test_default_target_directory(self):
        actual, expected = self.run_with_env(None)
        self.assertEqual(actual, expected)
        self.assertTrue(actual.is_absolute())

    def test_absolute_override_honored(self):
        with tempfile.TemporaryDirectory() as tmp:
            override = str(Path(tmp) / 'custom-target')
            actual, expected = self.run_with_env(override)
        self.assertEqual(actual, expected)
        self.assertEqual(actual.name, 'custom-target')
        self.assertNotEqual(actual, ROOT / 'target')

    def test_relative_override_matches_cargo(self):
        actual, expected = self.run_with_env('relative-custom-target-check')
        self.assertEqual(actual, expected)
        self.assertTrue(actual.is_absolute())
        self.assertNotEqual(actual, ROOT / 'target')


if __name__ == '__main__':
    unittest.main()
