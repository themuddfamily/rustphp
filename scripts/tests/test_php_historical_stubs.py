"""Regression fixtures for independently sourced PHP availability corrections."""
from importlib.machinery import SourceFileLoader
from pathlib import Path
import tempfile
import unittest

historical = SourceFileLoader('php_historical_stubs', str(Path(__file__).resolve().parents[1] / 'php-historical-stubs.py')).load_module()


class HistoricalAvailability(unittest.TestCase):
    def test_registration_corrects_first_endpoint_and_preserves_signature_variants(self):
        with tempfile.TemporaryDirectory() as temporary:
            source = Path(temporary)
            (source / 'LICENSE').write_text('Fixture license')
            (source / 'registrations.c').write_text('REGISTER_SPL_SUB_CLASS_EX(RuntimeException, Exception, NULL, NULL);\nPHP_FE(utf8_encode, arginfo_utf8_encode)')
            members = {
                'SPL/RuntimeException.php': b"<?php\n#[\\Since('8.1')]\nclass RuntimeException {}",
                'standard/utf8_decode.php': b'<?php\nfunction utf8_decode(string $string): string {}',
                'standard/str_contains.php': b'<?php\nfunction str_contains(string $haystack, string $needle): bool {}',
                'standard/utf8_encode.php': b"<?php\n#[\\Until('8.4')]\nfunction utf8_encode(string $string): string {}\n#[\\Since('8.4')]\nfunction utf8_encode(string $string): string {}",
            }
            historical.apply(source, members)
            self.assertNotIn(b'Since', members['SPL/RuntimeException.php'])
            self.assertIn(b"Since('8.0')", members['standard/str_contains.php'])
            self.assertIn(b"Until('8.4')", members['standard/utf8_encode.php'])
            self.assertIn(b"Since('8.4')", members['standard/utf8_encode.php'])
            self.assertEqual(members['standard/utf8_encode.php'].count(b"mb_convert_encoding(%parameter0%, 'UTF-8', 'ISO-8859-1')"), 2)
            self.assertIn(b"mb_convert_encoding(%parameter0%, 'ISO-8859-1', 'UTF-8')", members['standard/utf8_decode.php'])
            self.assertIn(b"Until('8.0')", members['Core/historical/create_function.php'])


if __name__ == '__main__':
    unittest.main()
