"""Offline regression fixtures; run explicitly in final verification."""
import hashlib
import importlib.util
import tempfile
import unittest
from pathlib import Path

spec = importlib.util.spec_from_file_location('readiness', Path(__file__).with_name('release-readiness.py'))
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)


class ReadinessTests(unittest.TestCase):
    def test_complete_assets_then_tamper_missing_duplicate_and_traversal(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            names = [f'rustphp-0.1.0-linux-{a}.tar.gz' for a in ('x86_64', 'aarch64')]
            names += [f'rustphp-0.1.0-windows-{a}-setup.exe' for a in ('x86_64', 'arm64')]
            names += ['RustPHP-0.1.0-universal.dmg']
            for name in names:
                (root / name).write_bytes(b'fixture')
            checksum = hashlib.sha256(b'fixture').hexdigest()
            index = root / 'SHA256SUMS'
            original = ''.join(f'{checksum}  {name}\n' for name in names)
            index.write_text(original)
            self.assertEqual(module.validate(root, '0.1.0'), [])
            (root / 'nested').mkdir()
            self.assertIn('expected a regular file: nested', module.validate(root, '0.1.0'))
            (root / names[0]).write_bytes(b'changed')
            self.assertTrue(any('mismatched' in e for e in module.validate(root, '0.1.0')))
            (root / names[1]).unlink()
            index.write_text(original + f'{checksum}  {names[0]}\n{checksum}  ../outside\n')
            errors = module.validate(root, '0.1.0')
            for fragment in ('missing updater', 'duplicate', 'invalid checksum', 'absent asset'):
                self.assertTrue(any(fragment in e for e in errors), errors)


if __name__ == '__main__':
    unittest.main()
