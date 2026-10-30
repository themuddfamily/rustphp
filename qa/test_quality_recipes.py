"""Authored, unexecuted regression checks for source-only quality infrastructure."""
import importlib.util
import os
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
        self.assertIn('php', recipe.stage_command('fuzz'))
        self.assertNotIn('python', recipe.stage_command('fuzz'))
        for stage in ('oracle-valid', 'oracle-mutation'):
            with self.assertRaises(ValueError): recipe.stage_command(stage)
            command = recipe.stage_command(stage, python=True)
            self.assertEqual(command[command.index('--features') + 1], 'python')
        for command in recipe.STAGES.values():
            self.assertNotIn('install', command)
            self.assertNotIn('publish', command)
            # Dependency-resolving Cargo gates must honor their reviewed lock;
            # offline mode alone still permits rewriting a local lockfile.
            if command[:2] in (['cargo', 'test'], ['cargo', 'build'],
                               ['cargo', 'clippy'], ['cargo', 'bench']):
                cargo_arguments = command[:command.index('--')] if '--' in command else command
                self.assertIn('--locked', cargo_arguments)
        # Standalone QA gates must keep their own manifest and intended scope:
        # the normal QA suite excludes the explicitly requested ignored corpus.
        for stage in ('qa', 'corpus', 'bench'):
            command = recipe.STAGES[stage]
            self.assertEqual(command[command.index('--manifest-path') + 1], 'qa/Cargo.toml')
        self.assertNotIn('--ignored', recipe.STAGES['qa'])
        qa_command = recipe.STAGES['qa']
        self.assertIn('--no-fail-fast', qa_command[:qa_command.index('--')])
        self.assertIn('--test-threads=2', recipe.STAGES['qa'])
        self.assertIn('--ignored', recipe.STAGES['corpus'])
        self.assertIn('--test-threads=1', recipe.STAGES['corpus'])
        self.assertEqual(recipe.STAGES['corpus'][recipe.STAGES['corpus'].index('--test') + 1], 'parser_sources')
        python_corpus = recipe.stage_command('corpus', python=True)
        self.assertEqual(python_corpus[python_corpus.index('--test') + 1], 'python_parser_sources')
        self.assertEqual(recipe.STAGES['bench'][recipe.STAGES['bench'].index('--bench') + 1], 'editor_pipeline')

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


class QualityAdmissionContracts(unittest.TestCase):
    """UNEXECUTED: isolated source fixtures; never invoke Cargo or tools."""
    def test_temporary_root_rejects_desktop_and_top_level_paths(self):
        from unittest.mock import patch
        recipe = load('quality_admission', ROOT / 'scripts/quality.py')
        with patch.object(Path, 'is_dir', return_value=True):
            for path in ('/tmp','/tmp/rustphp-existing','/tmp/rustpy-work','/root/profile','/tmp/unrelated/child'):
                with self.assertRaises(ValueError): recipe.allocated_temporary(path)
            self.assertEqual(recipe.allocated_temporary('/tmp/rustphp-existing/final'),Path('/tmp/rustphp-existing/final'))
            self.assertEqual(recipe.allocated_temporary('/tmp/rustpy-work/final'),Path('/tmp/rustpy-work/final'))

    def test_each_declared_corpus_root_must_contribute_inputs(self):
        from unittest.mock import patch
        recipe = load('quality_corpus_admission', ROOT / 'scripts/quality.py')
        with patch.object(Path,'is_dir',return_value=True), patch.object(Path,'is_symlink',return_value=False), patch.object(Path,'is_file',return_value=True):
            with patch.object(recipe,'_corpus_files',side_effect=[[Path('/fixture/one/valid.php')],[Path('/fixture/empty/readme.txt')]]):
                with self.assertRaises(ValueError): recipe.admitted_corpus('/fixture/one:/fixture/empty')
            with patch.object(recipe,'_corpus_files',return_value=[Path('/fixture/stubs/module.pyi')]):
                with self.assertRaises(ValueError): recipe.admitted_corpus('/fixture/stubs',('.py',))
            with self.assertRaises(ValueError): recipe.admitted_corpus(':/fixture/one')
        with patch.object(Path,'is_dir',return_value=True), patch.object(Path,'is_symlink',return_value=False), patch.object(Path,'is_file',return_value=False), patch.object(recipe,'_corpus_files',return_value=[Path('/fixture/pipe.php')]):
            with self.assertRaises(ValueError): recipe.admitted_corpus('/fixture')

    def test_fuzz_corpus_and_artifacts_are_isolated_from_tracked_seeds(self):
        from unittest.mock import patch
        recipe = load('quality_fuzz_admission', ROOT / 'scripts/quality.py')
        with patch.object(Path,'mkdir'):
            command = recipe.fuzz_arguments(recipe.STAGES['fuzz'],Path('/tmp/rustphp-root/final/gate'))
        first = command[command.index('--')+1]
        second = command[command.index('--')+2]
        self.assertEqual(first,'/tmp/rustphp-root/final/gate/fuzz-corpus')
        self.assertEqual(second,str(ROOT/'qa/fuzz/corpus/php'))
        self.assertIn('-artifact_prefix=/tmp/rustphp-root/final/gate/fuzz-artifacts/',command)
        with patch.object(Path,'mkdir'):
            command = recipe.fuzz_arguments(recipe.stage_command('fuzz', python=True),Path('/tmp/rustphp-root/final/python-gate'),python=True)
        self.assertEqual(command[command.index('--')+2],str(ROOT/'qa/fuzz/corpus/python'))

    def test_offline_app_paths_and_caps_override_real_user_environment(self):
        from unittest.mock import patch
        recipe = load('quality_environment', ROOT / 'scripts/quality.py')
        before=dict(RUSTPHP_CONFIG_DIR='/root/real-profile',CARGO_TARGET_DIR='/existing/shared-target',RAYON_NUM_THREADS='64',RUSTPHP_TRUST_ALL='1')
        with patch.object(Path,'mkdir'):
            after=recipe.gate_environment(before,Path('/tmp/rustphp-root/final/gate'))
        self.assertEqual(after['RUSTPHP_CONFIG_DIR'],'/tmp/rustphp-root/final/gate/config')
        self.assertEqual(after['CARGO_TARGET_DIR'],before['CARGO_TARGET_DIR'])
        self.assertEqual(after['CARGO_NET_OFFLINE'],'true')
        self.assertEqual(after['RUSTUP_AUTO_INSTALL'],'0')
        self.assertNotIn('RUSTPHP_TRUST_ALL',after)
        for key in ('CARGO_BUILD_JOBS','RAYON_NUM_THREADS','RUST_TEST_THREADS'):
            self.assertEqual(after[key],'2')
        self.assertEqual(before['RAYON_NUM_THREADS'],'64')
        deny = recipe.STAGES['deny']
        self.assertEqual(deny[:2], ['cargo', 'deny'])
        self.assertIn('--frozen', deny)
        self.assertLess(deny.index('--frozen'), deny.index('check'))
        self.assertEqual(deny[deny.index('--config') + 1], 'qa/deny.toml')

class BoundedCorpusDiscoveryContracts(unittest.TestCase):
    """Source fixtures only: no Cargo, corpus parser or project source execution."""

    def test_script_and_native_reader_share_the_entry_ceiling(self):
        import re
        recipe = load('quality_shared_discovery_bound', ROOT / 'scripts/quality.py')
        native = (ROOT / 'qa/tests/parser_sources.rs').read_text(encoding='utf-8')
        value = re.search(r'const MAX_ENTRIES: usize = ([0-9_]+);', native)
        self.assertIsNotNone(value)
        self.assertEqual(recipe.MAX_CORPUS_ENTRIES, int(value.group(1).replace('_', '')))
        self.assertEqual(recipe.MAX_CORPUS_ENTRIES, 50_000)

    def test_non_php_entries_and_early_valid_source_cannot_bypass_streaming_limit(self):
        from contextlib import nullcontext
        from types import SimpleNamespace
        from unittest.mock import patch
        for early_php in (False, True):
            recipe = load('quality_streaming_discovery_' + str(early_php), ROOT / 'scripts/quality.py')
            consumed = []

            def entries():
                # An eager list/os.walk-style materialization would consume the
                # fourth entry and fail this fixture before consulting its cap.
                for index in range(4):
                    consumed.append(index)
                    if index > 2:
                        raise AssertionError('unbounded directory materialization')
                    suffix = 'php' if early_php and index == 0 else 'txt'
                    yield SimpleNamespace(
                        path=f'/fixture/root/input{index}.{suffix}',
                        is_symlink=lambda: False,
                        is_dir=lambda **kwargs: False,
                        is_file=lambda **kwargs: True,
                    )

            with patch.object(Path, 'is_dir', return_value=True), \
                 patch.object(Path, 'is_symlink', return_value=False), \
                 patch.object(Path, 'is_file', return_value=True), \
                 patch.object(recipe, 'MAX_CORPUS_ENTRIES', 2), \
                 patch.object(recipe.os, 'scandir', return_value=nullcontext(entries())):
                with self.assertRaisesRegex(ValueError, 'directory entries'):
                    recipe.admitted_corpus('/fixture/root')
            self.assertEqual(consumed, [0, 1, 2])

    def test_entry_budget_is_shared_across_declared_roots(self):
        from contextlib import nullcontext
        from types import SimpleNamespace
        from unittest.mock import patch
        recipe = load('quality_multiple_root_discovery', ROOT / 'scripts/quality.py')

        def directory(path):
            entry = SimpleNamespace(
                path=str(path / 'input.php'), is_symlink=lambda: False,
                is_dir=lambda **kwargs: False, is_file=lambda **kwargs: True,
            )
            return nullcontext(iter([entry]))

        with patch.object(Path, 'is_dir', return_value=True), \
             patch.object(Path, 'is_symlink', return_value=False), \
             patch.object(Path, 'is_file', return_value=True), \
             patch.object(recipe, 'MAX_CORPUS_ENTRIES', 1), \
             patch.object(recipe.os, 'scandir', side_effect=directory):
            with self.assertRaisesRegex(ValueError, 'directory entries'):
                recipe.admitted_corpus('/fixture/one' + os.pathsep + '/fixture/two')


if __name__ == '__main__':
    unittest.main()
