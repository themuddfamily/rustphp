"""Focused importer regressions; run during the final verification stage."""
import importlib.util
from pathlib import Path
import unittest
import xml.etree.ElementTree as ET

spec = importlib.util.spec_from_file_location(
    'php_manual_stubs', Path(__file__).resolve().parents[1] / 'php-manual-stubs.py')
manual = importlib.util.module_from_spec(spec)
spec.loader.exec_module(manual)


class ManualSignatures(unittest.TestCase):
    def test_reference_and_optional_parameters(self):
        node = ET.fromstring('''<methodsynopsis>
          <type>bool</type><methodname>Example::fetch</methodname>
          <methodparam><type>mixed</type><parameter role="reference">result</parameter></methodparam>
          <methodparam choice="opt"><type>int</type><parameter>flags</parameter><initializer>EXAMPLE_DEFAULT</initializer></methodparam>
        </methodsynopsis>''')
        self.assertEqual(manual.signature(node), ('Example::fetch',
            'public function fetch(mixed &$result, int|null $flags = null): bool {}'))

    def test_constructor_has_no_return_type(self):
        node = ET.fromstring('''<methodsynopsis><type>void</type>
          <methodname>MongoDB\\Driver\\Manager::__construct</methodname>
        </methodsynopsis>''')
        self.assertEqual(manual.signature(node)[1], 'public function __construct() {}')

    def test_non_native_resource_type_is_not_emitted(self):
        self.assertEqual(manual.typename(ET.fromstring('<type>resource</type>')), '')

    def test_union_qualifies_namespaced_classes(self):
        node = ET.fromstring('<type class="union"><type>MongoDB\\BSON\\Document</type><type>null</type></type>')
        self.assertEqual(manual.typename(node), '\\MongoDB\\BSON\\Document|null')

    def test_malformed_method_name_is_ignored(self):
        node = ET.fromstring('<methodsynopsis><methodname>not a signature</methodname></methodsynopsis>')
        self.assertIsNone(manual.signature(node))


if __name__ == '__main__':
    unittest.main()
