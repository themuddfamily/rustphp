"""Supplemental manual constants/overloads; final verification stage fixtures."""
import contextlib
import importlib.util
import io
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import xml.etree.ElementTree as ET

spec = importlib.util.spec_from_file_location(
    'manual_overloads', Path(__file__).resolve().parents[1] / 'php-manual-stubs.py')
manual = importlib.util.module_from_spec(spec)
spec.loader.exec_module(manual)


class ManualOverloads(unittest.TestCase):
    def test_constant_fields_exclude_properties_and_invalid_names(self):
        node = ET.fromstring('''<classsynopsis>
          <fieldsynopsis><modifier>public</modifier><modifier>const</modifier><type>int</type><varname>Example::FLAG</varname></fieldsynopsis>
          <fieldsynopsis><modifier>public</modifier><varname>property</varname></fieldsynopsis>
          <fieldsynopsis><modifier>const</modifier><varname>bad name</varname></fieldsynopsis>
        </classsynopsis>''')
        self.assertEqual(list(manual.class_constants(node)), [('FLAG', 'int')])

    def test_invalid_qualified_names_are_rejected(self):
        for name in ['Vendor\\', 'Vendor\\\\name', 'Class::bad\\method', 'Class::method::other']:
            with self.subTest(name=name):
                self.assertIsNone(manual.signature(ET.fromstring(
                    '<methodsynopsis><methodname>' + name + '</methodname></methodsynopsis>')))

    def test_overload_docs_preserve_static_and_existing_summary(self):
        doc = manual.documentation('reference/example.xml', 'Convert values safely.')
        result = manual.overload_documentation(doc, [
            'public static function convert(string $value): int {}',
            'public static function convert(int $value): string {}',
        ])
        self.assertIn('Convert values safely.', result)
        self.assertIn('@see ' + manual.SOURCE, result)
        self.assertIn('\n * @overload public static function convert(int $value): string\n', result)
        self.assertTrue(result.endswith('\n */'))

    def test_generator_retains_overloads_without_duplicate_declarations(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source, output = root / 'source', root / 'output'
            extension = source / 'reference' / 'sample'
            extension.mkdir(parents=True)
            (source / 'bookinfo.xml').write_text('<bookinfo/>')
            synopsis = '''<methodsynopsis><type>{ret}</type><methodname>{name}</methodname>
              <methodparam><type>{typ}</type><parameter>value</parameter></methodparam></methodsynopsis>'''
            methods = ''.join(synopsis.format(ret=ret, name=name, typ=typ)
                              for name in ['Vendor\\convert', 'Vendor\\Box::convert']
                              for ret, typ in [('int', 'string'), ('string', 'int'), ('int', 'string')])
            (extension / 'api.xml').write_text('''<section><classsynopsis>
              <ooclass><classname>Vendor\\Box</classname></ooclass>
              <fieldsynopsis><modifier>const</modifier><type>int</type><varname>FLAG</varname></fieldsynopsis>
              <fieldsynopsis><modifier>const</modifier><type>int</type><varname>FLAG</varname></fieldsynopsis>
              </classsynopsis>''' + methods + '</section>')
            with patch.object(manual.subprocess, 'check_output', return_value=manual.PIN), contextlib.redirect_stdout(io.StringIO()):
                manual.generate(source, output)
            generated = (output / 'sample' / 'sample.php').read_text()
            self.assertEqual(generated.count('public const FLAG = null;'), 1)
            self.assertIn('@var int', generated)
            self.assertEqual(generated.count('function convert(string $value): int {}'), 2)
            self.assertNotIn('function convert(int $value): string {}', generated)
            self.assertIn('@overload function convert(int $value): string', generated)
            self.assertIn('@overload public function convert(int $value): string', generated)
            self.assertEqual(generated.count('@overload'), 2)


if __name__ == '__main__':
    unittest.main()
