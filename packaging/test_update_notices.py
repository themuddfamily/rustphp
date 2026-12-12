#!/usr/bin/env python3
"""Self-tests for packaging/update-notices.py on a synthetic repository tree.

Run: python3 packaging/test_update_notices.py
"""
import importlib.util
import io
import tarfile
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent


def load():
    spec = importlib.util.spec_from_file_location('update_notices', HERE / 'update-notices.py')
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def add(tar, name, text):
    data = text.encode()
    info = tarfile.TarInfo(name)
    info.size = len(data)
    tar.addfile(info, io.BytesIO(data))


class UpdateNotices(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.n = load()
        self.n.ROOT = self.root
        for _, path in self.n.SOURCES:
            p = self.root / path
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text(f'notice of {path}\n', encoding='utf-8')
        fonts = self.root / self.n.FONTS_DIR
        fonts.mkdir(parents=True)
        (fonts / 'Mono-Regular.ttf').write_bytes(b'\0')
        (fonts / 'LICENSE-mono.txt').write_text('mono font licence\n', encoding='utf-8')
        stubs = self.root / self.n.STUBS_PARENT / 'php-stubs'
        stubs.mkdir(parents=True)
        self.archive = stubs / 'php-stubs.tar.gz'

    def tearDown(self):
        self.tmp.cleanup()

    def write_archive(self, members):
        with tarfile.open(self.archive, 'w:gz') as tar:
            for name, text in members:
                add(tar, name, text)

    def test_tracked_lists_fonts_and_points_at_the_archive_without_its_licence(self):
        self.write_archive([('LICENSE', 'INDEPENDENT STUBS LICENCES\n'), ('Core/Core.php', '<?php\n')])
        text = self.n.tracked_text()
        self.assertIn('Bundled font licence (LICENSE-mono.txt)', text)
        self.assertNotIn('Mono-Regular.ttf', text)
        self.assertIn('crates/rustphp-index/php-stubs/php-stubs.tar.gz', text)
        self.assertNotIn('INDEPENDENT STUBS LICENCES', text)
        # Font licences keep their historical position, after tomli.
        self.assertLess(text.index('TOMLI-LICENSE'), text.index('LICENSE-mono.txt'))
        self.assertLess(text.index('LICENSE-mono.txt'), text.index('grammars/NOTICE.txt'))

    def test_packaged_adds_the_archive_licence_and_provenance_only(self):
        self.write_archive([('LICENSE', 'INDEPENDENT STUBS LICENCES\n'),
                            ('THIRD_PARTY_REVISION', 'commit abc\n'),
                            ('LICENSE-XDEBUG', 'Xdebug licence text\n'),
                            ('PHP_MANUAL_PROVENANCE.json', '{"manual_source": "abc"}\n'),
                            ('PHP_FIRST_PARTY_PROVENANCE.json', '{"extension_source": "def"}\n'),
                            ('PHP_HISTORICAL_PROVENANCE.json', '{"historical_source": "ghi"}\n'),
                            ('RUSTPHP_CORE_DOCS_PROVENANCE.json', '{"authored_docs": true}\n'),
                            ('Core/LICENSE', 'nested, not a notice\n'),
                            ('Core/Core.php', '<?php\n')])
        text = self.n.packaged_text()
        self.assertTrue(text.startswith(self.n.tracked_text()))
        self.assertIn('INDEPENDENT STUBS LICENCES', text)
        self.assertIn('commit abc', text)
        self.assertIn('Xdebug licence text', text)
        self.assertIn('{"manual_source": "abc"}', text)
        self.assertIn('{"extension_source": "def"}', text)
        self.assertIn('{"historical_source": "ghi"}', text)
        self.assertIn('{"authored_docs": true}', text)
        self.assertNotIn('nested, not a notice', text)

    def test_packaged_refuses_an_archive_without_licence(self):
        self.write_archive([('Core/Core.php', '<?php\n')])
        with self.assertRaises(SystemExit):
            self.n.packaged_text()

    def test_vendor_names_are_detected_case_insensitively(self):
        name = bytes.fromhex('4a6574427261696e73').decode()  # mixed case
        self.assertTrue(self.n.vendor_names(f'Copyright {name} s.r.o.'))
        self.assertFalse(self.n.vendor_names('Copyright The PHP Group'))

    def test_main_refuses_vendor_named_tracked_sources_and_writes_packaged_file(self):
        self.write_archive([('LICENSE', 'INDEPENDENT STUBS LICENCES\n')])
        out = self.root / 'out' / 'NOTICES.txt'
        import sys
        argv = sys.argv
        try:
            sys.argv = ['update-notices.py', '--packaged', str(out)]
            self.assertEqual(self.n.main(), 0)
            self.assertIn('INDEPENDENT STUBS LICENCES', out.read_text(encoding='utf-8'))
            sys.argv = ['update-notices.py']
            self.n.main()
            sys.argv = ['update-notices.py', '--check']
            self.n.main()  # fresh: no exit
            vendor = bytes.fromhex('6a6574627261696e73').decode()
            (self.root / self.n.FONTS_DIR / 'LICENSE-mono.txt').write_text(f'(c) {vendor}\n', encoding='utf-8')
            with self.assertRaises(SystemExit):
                self.n.main()
        finally:
            sys.argv = argv


if __name__ == '__main__':
    unittest.main()
