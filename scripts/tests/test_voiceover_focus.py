"""Exercise keyboard isolation without requiring a Mac or sending OS events."""
import runpy
import sys
import unittest
from pathlib import Path
from unittest.mock import Mock, patch


class VoiceOverFocusTests(unittest.TestCase):
    def test_losing_focus_stops_text_and_shortcuts(self):
        script = Path(__file__).resolve().parents[1] / "qa/macos-perf-a11y/voiceover_acceptance.py"
        services = Mock()
        services.AXUIElementCopyAttributeValue.side_effect = [(0, True), (0, False), (1, None)]
        with patch.dict(sys.modules, {"ApplicationServices": services}):
            probe = runpy.run_path(str(script))
        app = object()
        with patch("subprocess.run") as run:
            with self.assertRaisesRegex(RuntimeError, "foreground focus"):
                probe["send_text"](app, "ab")
            with self.assertRaisesRegex(RuntimeError, "foreground focus"):
                probe["send_key"](app, "return")
            run.assert_called_once()
            self.assertIn('keystroke "a"', run.call_args.args[0][-1])
            services.AXUIElementCopyAttributeValue.assert_called_with(app, "AXFrontmost", None)
