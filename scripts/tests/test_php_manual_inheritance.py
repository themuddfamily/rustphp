"""Manual relationship regressions; execute during final verification only."""
import contextlib
import importlib.util
import io
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import xml.etree.ElementTree as ET

spec = importlib.util.spec_from_file_location(
    'php_manual_inheritance', Path(__file__).resolve().parents[1] / 'php-manual-stubs.py')
manual = importlib.util.module_from_spec(spec)
spec.loader.exec_module(manual)


class ManualInheritance(unittest.TestCase):
    def test_class_parent_and_interfaces_are_absolute(self):
        node = ET.fromstring(r'''<classsynopsis>
          <ooclass><classname>Vendor\Child</classname></ooclass>
          <ooclass><modifier>extends</modifier><classname>RuntimeException</classname></ooclass>
          <oointerface><interfacename>Vendor\Contract</interfacename></oointerface>
          <oointerface><interfacename>Iterator</interfacename></oointerface>
        </classsynopsis>''')
        self.assertEqual(manual.class_declaration(node), (
            r'Vendor\Child', 'class',
            r'class Child extends \RuntimeException implements \Vendor\Contract, \Iterator'))

    def test_interface_multiple_parents_deduplicate_and_exclude_self(self):
        node = ET.fromstring(r'''<classsynopsis class="interface">
          <oointerface><interfacename>Vendor\Contract</interfacename></oointerface>
          <oointerface><interfacename>Traversable</interfacename></oointerface>
          <oointerface><interfacename>Countable</interfacename></oointerface>
          <oointerface><interfacename>countable</interfacename></oointerface>
          <oointerface><interfacename>Vendor\Contract</interfacename></oointerface>
        </classsynopsis>''')
        self.assertEqual(manual.class_declaration(node)[2],
                         r'interface Contract extends \Traversable, \Countable')

    def test_synopsis_info_repeats_owner_and_lists_implemented_interfaces(self):
        node = ET.fromstring(r"""<classsynopsis>
          <ooclass><classname>Ds\Deque</classname></ooclass>
          <classsynopsisinfo>
            <ooclass><classname>Ds\Deque</classname></ooclass>
            <oointerface><interfacename>Ds\Sequence</interfacename></oointerface>
          </classsynopsisinfo>
        </classsynopsis>""")
        self.assertEqual(manual.class_declaration(node)[2], r'class Deque implements \Ds\Sequence')

    def test_invalid_and_nested_relationships_are_omitted(self):
        node = ET.fromstring('''<classsynopsis>
          <ooclass><classname>Child</classname></ooclass>
          <ooclass><classname>prose parent</classname></ooclass>
          <oointerface><interfacename /></oointerface>
          <classsynopsis><ooclass><classname>Unrelated</classname></ooclass></classsynopsis>
        </classsynopsis>''')
        self.assertEqual(manual.class_declaration(node)[2], 'class Child')

    def test_generated_interface_and_inherited_class_keep_methods(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source, output = root / 'source', root / 'output'
            extension = source / 'reference' / 'example'
            extension.mkdir(parents=True)
            (source / 'bookinfo.xml').write_text('<bookinfo />')
            (extension / 'constants.xml').write_text(r"""<appendix><varlistentry>
              <term><constant>Vendor\Normal</constant><type>int</type></term>
              <term><constant>Child::SKIP</constant></term>
              <listitem><constant>MENTION_ONLY</constant></listitem>
            </varlistentry></appendix>""")
            (extension / 'classes.xml').write_text(r'''<section>
              <refnamediv><refname>Vendor\Child::size</refname>
                <refpurpose>Count <literal>elements</literal> */ safely</refpurpose>
              </refnamediv>
              <classsynopsis class="interface">
                <oointerface><interfacename>Vendor\Contract</interfacename></oointerface>
              </classsynopsis>
              <classsynopsis>
                <ooclass><classname>Vendor\Child</classname></ooclass>
                <ooclass><classname>RuntimeException</classname></ooclass>
                <oointerface><interfacename>Vendor\Contract</interfacename></oointerface>
              </classsynopsis>
              <methodsynopsis><type>int</type><methodname>Vendor\Contract::size</methodname></methodsynopsis>
              <methodsynopsis><type>int</type><methodname>Vendor\Child::size</methodname></methodsynopsis>
            </section>''')
            with patch.object(manual.subprocess, 'check_output', return_value=manual.PIN), contextlib.redirect_stdout(io.StringIO()):
                manual.generate(source, output)
            generated = (output / 'example' / 'example.php').read_text()
            self.assertIn('namespace Vendor {', generated)
            self.assertIn('const Normal = null;', generated)
            self.assertIn('@var int', generated)
            self.assertNotIn('SKIP', generated)
            self.assertNotIn('MENTION_ONLY', generated)
            self.assertIn('Count elements * / safely', generated)
            self.assertIn(r'class Child extends \RuntimeException implements \Vendor\Contract {', generated)
            self.assertIn('public function size(): int {}', generated)
            self.assertIn('interface Contract {\n    /** @see ', generated)
            self.assertIn('public function size(): int;', generated)


if __name__ == '__main__':
    unittest.main()
