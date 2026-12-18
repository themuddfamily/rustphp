"""Cancellation timing fixtures; no macOS process launch required."""
import importlib.util
from pathlib import Path
import unittest

spec = importlib.util.spec_from_file_location("perf_macos", Path(__file__).with_name("perf_macos.py"))
perf = importlib.util.module_from_spec(spec)
spec.loader.exec_module(perf)


class CancellationSweep(unittest.TestCase):
    def test_waits_cross_debounce_and_edits_balance(self):
        commands = ["mark cancellation", "old phase", "mark power-save-on", "mark end"]
        result = perf.sweep_script(commands, 300)
        waits = [float(command.split()[1]) for command in result if command.startswith("wait ")]
        self.assertLess(min(waits), .3)
        self.assertGreater(max(waits), .4)
        self.assertEqual(result.count("type x"), 300)
        self.assertEqual(result.count("key Backspace"), 300)
        self.assertEqual(result[-2:], commands[-2:])
        self.assertNotIn("old phase", result)

    def test_largefile_commands_remain_valid(self):
        commands = ["mark start", "mark navigate", "mark end"]
        self.assertEqual(perf.sweep_script(commands, 300), commands)
