"""UNEXECUTED: planning/identity fixtures, never launch GUI or child processes."""
import hashlib
from pathlib import Path
import unittest
from unittest.mock import MagicMock
import json
from driver import (DEFAULT_CORES, MILLION_MARKER, MILLION_TARGET, native_module, active_document, million_build_command, ROADMAP_TARGET_PROFILE, SMOKE, combined_result, descendants, input_commands, measured_binary, million_result,
                    native_contract, process_tree_rss, smoke_binary, smoke_command, smoke_environment, test_executable as built_test_executable, worker_plan)


class SmokeRouteContracts(unittest.TestCase):
    def test_only_unchanged_wrapper_is_the_native_entrypoint(self):
        command = smoke_command(Path('/fixture'),Path('/fixture/a.php'),Path('/evidence/input'),Path('/evidence'))
        self.assertTrue(command[0].endswith('/scripts/smoke.sh'))
        self.assertNotIn('rustphp',command[1:])
        self.assertIn('--input-script',command)

    def test_inherited_desktop_and_broad_trust_are_removed(self):
        before = dict(DISPLAY=':0',WAYLAND_DISPLAY='real-desktop',RUSTPHP_TRUST_ALL='1',RUSTPHP_CONFIG_DIR='/isolated/config')
        after = smoke_environment(before,70,'release',300,295)
        self.assertNotIn('DISPLAY',after)
        self.assertNotIn('WAYLAND_DISPLAY',after)
        self.assertNotIn('RUSTPHP_TRUST_ALL',after)
        self.assertEqual(after['RUSTPHP_SMOKE_UNTRUSTED'],'1')
        self.assertEqual(after['RUSTPHP_SMOKE_DELAY'],'70')
        self.assertEqual(before['DISPLAY'],':0')
        self.assertEqual(after['RUSTPHP_SMOKE_PROFILE'],'release')
        self.assertEqual(after['RUSTPHP_SMOKE_TIMEOUT'],'300')
        self.assertEqual(after['RUSTPHP_SMOKE_AWAIT_SCRIPT'],'1')
        self.assertEqual(after['RUSTPHP_SMOKE_DEADLINE'],'295')
        self.assertEqual(after['RUSTPHP_SMOKE_RENDERER'],'software')
        self.assertEqual(smoke_environment(before,70,'release',300,295,'gpu')['RUSTPHP_SMOKE_RENDERER'],'gpu')

    def test_native_budget_is_configurable_and_capture_waits_within_it(self):
        self.assertEqual(native_contract(90,'software'),(70,85))
        self.assertEqual(native_contract(300,'software'),(90,295))
        self.assertEqual(native_contract(90,'gpu'),(70,85))
        for seconds,renderer in ((901,'software'),(59,'software'),(901,'gpu'),(90,'vulkan')):
            with self.assertRaises(ValueError): native_contract(seconds,renderer)

    def test_smoke_wrapper_selects_profile_binary_and_timeout(self):
        text = SMOKE.read_text()
        self.assertIn('RUSTPHP_SMOKE_PROFILE:-debug',text)
        self.assertIn('RUSTPHP_SMOKE_TIMEOUT:-120',text)
        self.assertIn('xvfb-run',text)
        # Software stays the default; the GPU mode keeps the private Xvfb.
        self.assertIn('RUSTPHP_SMOKE_RENDERER:-software',text)
        self.assertIn('export LIBGL_ALWAYS_SOFTWARE=1',text)
        self.assertIn('GALLIUM_DRIVER=d3d12',text)
        self.assertTrue(str(smoke_binary('release')).endswith('target/release/rustphp'))

    def test_worker_count_and_core_cap_are_explicit(self):
        self.assertEqual(DEFAULT_CORES, 2)
        self.assertEqual(worker_plan(2), (2,1))
        self.assertEqual(worker_plan(1), (1,1))
        self.assertEqual(worker_plan(2,2), (2,2))
        for cores,workers in ((0,None),(3,None),(10,10),(2,3),(2,0),(1,2)):
            with self.assertRaises(ValueError): worker_plan(cores,workers)

    def test_script_steps_are_marked_and_waits_scale(self):
        commands,marks = input_commands('native10k',2.0)
        self.assertEqual(marks,['start','typing','cancellation','power-save-on','power-save-off','invalidate-caches','invalidate-caches-apply','save','end'])
        # The action opens the Invalidate Caches dialog; a second Enter (its
        # default button) applies it before the script moves on.
        opened = commands.index('typefast Invalidate Caches')
        applied = commands.index('mark invalidate-caches-apply')
        self.assertEqual(commands[opened+2],'key Enter')
        self.assertLess(opened,applied)
        self.assertEqual(commands[applied+1],'key Enter')
        self.assertTrue(commands[applied+2].startswith('wait '))
        self.assertIn('wait 6',commands)
        self.assertEqual(commands[-1],'mark end')
        _,marks = input_commands('largefile')
        self.assertEqual(marks,['start','navigate','save','end'])

    def test_million_runs_the_built_test_executable_not_cargo(self):
        messages = [json.dumps(dict(reason='compiler-artifact',target=dict(name='rustphp_analysis',kind=['lib']),executable=None)),
                    'not json',
                    json.dumps(dict(reason='compiler-artifact',target=dict(name=MILLION_TARGET,kind=['test']),executable='/t/release/deps/php_million_line_project-abc')),
                    json.dumps(dict(reason='build-finished',success=True))]
        self.assertEqual(str(built_test_executable(messages)),'/t/release/deps/php_million_line_project-abc')
        with self.assertRaises(ValueError): built_test_executable(messages[:2])

    def test_million_build_is_native_php_opt_out_and_uses_the_shared_lock(self):
        command = million_build_command(Path('/shared/cargo.lock'))
        self.assertEqual(command[:4], ['flock','--exclusive','/shared/cargo.lock','cargo'])
        self.assertIn('--no-default-features',command)
        self.assertIn('--release',command)
        self.assertEqual(command[command.index('--test')+1], 'php_million_line_project')

    def test_native_generators_are_php_and_real_five_thousand_line_input(self):
        source = native_module(42)
        self.assertTrue(source.startswith('<?php\n'))
        self.assertIn('final class Module42', source)
        self.assertIn('compute(int $value): int', source)
        self.assertNotIn('def compute_',source)
        # Pure bounded text fixture; never creates the 10k/100k/million project.
        active = active_document('native10k')
        self.assertEqual(len(active.splitlines()), 5000)
        self.assertTrue(active.startswith('<?php\n'))
        self.assertTrue(active.endswith('$result = $value_4997;\n'))

    def test_million_result_requires_complete_native_metrics_within_limits(self):
        measured = dict(schema=1, language='php',files=512,lines=1_200_000,nonblank_code_lines=1_100_000,
                        source_bytes=40_000_000,index_scanned=512,index_reused=512,symbols=30_000,
                        diagnostic_files=512,anchor_diagnostics=512,retained_source_files=512,
                        retained_source_bytes=40_000_000,parse_cache_eviction_proven=True,
                        all_sources_released=True,parallel_serial_equivalent=True,analysis_workers=2,
                        phase_ms={key:12.0 for key in ('generation','parser','index','warm_index','inspection','reinspect')})
        raw = MILLION_MARKER + json.dumps(measured) + '\ntest result: ok. 1 passed; 0 failed'
        metadata = dict(timed_out=False,cpus=[0,1],workers=2,limit_seconds=300)
        self.assertEqual(million_result(raw,0,metadata)['status'],'pass')
        self.assertEqual(million_result(raw,0,dict(metadata,timed_out=True))['status'],'fail')
        self.assertEqual(million_result(raw,0,dict(metadata,memory_limit_exceeded=True))['status'],'fail')
        for key,bad in [('language','python'),('lines',999999),('nonblank_code_lines',899999),
                        ('anchor_diagnostics',511),('index_reused',0),('all_sources_released',False),
                        ('parse_cache_eviction_proven',False),('parallel_serial_equivalent',False),
                        ('analysis_workers',10),('phase_ms',{})]:
            invalid = MILLION_MARKER + json.dumps(dict(measured, **{key:bad})) + '\n1 passed; 0 failed'
            self.assertEqual(million_result(invalid,0,metadata)['status'],'fail',key)
        for invalid in ['1 passed; 0 failed',
                        '1000064 lines (900032 nonblank Python lines) / 128 files: 12s\n1 passed; 0 failed',
                        raw + '\n' + MILLION_MARKER + json.dumps(measured)]:
            self.assertEqual(million_result(invalid,0,metadata)['status'],'fail')

    def test_both_profiles_are_reported_and_release_carries_the_roadmap_target(self):
        self.assertEqual(ROADMAP_TARGET_PROFILE,'release')
        result = combined_result(dict(debug=dict(status='fail'),release=dict(status='pass')))
        self.assertEqual(result['status'],'pass')
        self.assertFalse(result['profiles']['debug']['applies_to_roadmap_target'])
        self.assertTrue(result['profiles']['release']['applies_to_roadmap_target'])
        self.assertEqual(combined_result(dict(debug=dict(status='pass')))['status'],'fail')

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
        # xvfb-run -> Xvfb sibling and timeout -> actual RustPHP -> owned helper.
        parents={10:1,11:10,12:10,13:12,14:13,90:1}
        resident={10:10,11:500,12:10,13:100,14:30,90:9999}
        self.assertEqual(descendants(13,parents),{13,14})
        self.assertEqual(process_tree_rss(13,parents,resident),130)
        self.assertEqual(process_tree_rss(10,parents,resident),650)
