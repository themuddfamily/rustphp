"""Regression fixtures for official source constant extraction (stdlib unittest)."""
import json
from pathlib import Path
import subprocess
import unittest


class ConstantExtraction(unittest.TestCase):
    def test_global_and_namespace_constants_exclude_class_members(self):
        source = b'''<?php
namespace {
    /** @var int */
    const GLOBAL_VALUE = UNKNOWN;
    class Example { public const MEMBER = 1; }
    interface Contract { const MEMBER = 2; }
}
namespace Demo {
    const NAMESPACED_VALUE = "text";
    enum Kind: string { case One = 'one'; public const MEMBER = 3; }
}
'''
        helper = Path(__file__).resolve().parents[1] / 'php-stub-constants.php'
        actual = json.loads(subprocess.check_output(['php', str(helper)], input=source))
        self.assertEqual([(item['namespace'], item['declaration']) for item in actual], [
            ('', 'const GLOBAL_VALUE = UNKNOWN;'),
            ('Demo', 'const NAMESPACED_VALUE = "text";'),
        ])
        self.assertEqual(actual[0]['doc'], '/** @var int */')


if __name__ == '__main__':
    unittest.main()
