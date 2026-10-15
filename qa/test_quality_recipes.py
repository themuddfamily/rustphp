"""Authored, unexecuted regression checks for source-only quality infrastructure."""
import importlib.util
from pathlib import Path
import unittest
ROOT = Path(__file__).resolve().parent.parent

def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module

class QualityRecipes(unittest.TestCase):
    def test_automation_is_explicit_and_unconditionally_disabled(self):
        for name in ("ci.yml", "release.yml"):
            text = (ROOT / '.github/workflows' / name).read_text()
            self.assertNotIn('\n  push:', text)
            self.assertNotIn('\n  pull_request:', text)
            self.assertIn('workflow_dispatch:', text)
            jobs = text.split('\njobs:\n', 1)[1]
            blocks = []
            for line in jobs.splitlines():
                if line.startswith('  ') and not line.startswith('   ') and line.endswith(':'):
                    blocks.append([])
                if blocks:
                    blocks[-1].append(line)
            self.assertTrue(blocks)
            for block in blocks:
                self.assertIn('    if: ${{ false }}', block)

    def test_expensive_gates_are_explicit_and_fuzz_is_bounded(self):
        recipe = load('quality_recipe', ROOT / 'scripts/quality.py')
        self.assertIn('bench', recipe.STAGES)
        self.assertIn('fuzz', recipe.STAGES)
        self.assertIn('-jobs=1', recipe.STAGES['fuzz'])
        self.assertIn('-max_total_time=60', recipe.STAGES['fuzz'])
        for command in recipe.STAGES.values():
            self.assertNotIn('install', command)
            self.assertNotIn('publish', command)

    def test_keymap_generation_retains_unbound_and_alternative_bindings(self):
        generator = load('keymap_reference', ROOT / 'scripts/update-keymap-reference.py')
        rendered = generator.render('''
        Save => ("SaveDocument", "Save", ["Ctrl+S", "Meta+S"]),
        Unbound => ("Extra", "Extra Action", []),
        ''')
        self.assertIn('Ctrl+S; Meta+S', rendered)
        self.assertIn('| `Extra` | Unbound |', rendered)
        with self.assertRaises(ValueError):
            generator.render('invalid schema')

if __name__ == '__main__':
    unittest.main()
