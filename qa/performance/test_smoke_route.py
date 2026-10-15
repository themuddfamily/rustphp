"""UNEXECUTED: planning/identity fixtures, never launch GUI or child processes."""
import hashlib
from pathlib import Path
import unittest
from unittest.mock import MagicMock
from driver import descendants, measured_binary, native_contract, process_tree_rss, smoke_command, smoke_environment


class SmokeRouteContracts(unittest.TestCase):
    def test_only_unchanged_wrapper_is_the_native_entrypoint(self):
        command = smoke_command(Path('/fixture'),Path('/fixture/a.py'),Path('/evidence/input'),Path('/evidence'))
        self.assertTrue(command[0].endswith('/scripts/smoke.sh'))
        self.assertNotIn('rustpy',command[1:])
        self.assertIn('--input-script',command)

    def test_inherited_desktop_and_broad_trust_are_removed(self):
        before = dict(DISPLAY=':0',WAYLAND_DISPLAY='real-desktop',RUSTPY_TRUST_ALL='1',RUSTPY_CONFIG_DIR='/isolated/config')
        after = smoke_environment(before,70)
        self.assertNotIn('DISPLAY',after)
        self.assertNotIn('WAYLAND_DISPLAY',after)
        self.assertNotIn('RUSTPY_TRUST_ALL',after)
        self.assertEqual(after['RUSTPY_SMOKE_UNTRUSTED'],'1')
        self.assertEqual(after['RUSTPY_SMOKE_DELAY'],'70')
        self.assertEqual(before['DISPLAY'],':0')

    def test_hardware_and_overlong_native_requests_are_unavailable_not_truncated(self):
        self.assertEqual(native_contract(90,'software'),70)
        self.assertEqual(native_contract(110,'software'),90)
        for seconds,renderer in ((300,'software'),(120,'software'),(30,'software'),(90,'gpu')):
            with self.assertRaises(ValueError): native_contract(seconds,renderer)

    def test_different_requested_binary_cannot_be_measured_under_smoke_hash(self):
        requested = MagicMock(spec=Path)
        actual = MagicMock(spec=Path)
        requested.is_file.return_value = actual.is_file.return_value = True
        requested.read_bytes.return_value = b'alternate-release'
        actual.read_bytes.return_value = b'actual-smoke-debug'
        with self.assertRaises(ValueError): measured_binary(requested,actual)
        requested.read_bytes.return_value = b'actual-smoke-debug'
        _,digest=measured_binary(requested,actual)
        self.assertEqual(digest,hashlib.sha256(b'actual-smoke-debug').hexdigest())

    def test_app_tree_excludes_wrapper_xvfb_but_safety_tree_includes_them(self):
        # xvfb-run -> Xvfb sibling and timeout -> actual RustPy -> owned helper.
        parents={10:1,11:10,12:10,13:12,14:13,90:1}
        resident={10:10,11:500,12:10,13:100,14:30,90:9999}
        self.assertEqual(descendants(13,parents),{13,14})
        self.assertEqual(process_tree_rss(13,parents,resident),130)
        self.assertEqual(process_tree_rss(10,parents,resident),650)
