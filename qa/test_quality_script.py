"""Unexecuted source fixtures for the final-gate wrapper's language boundary.

These tests plan commands and use isolated fixture directories. They never
launch Cargo, a fuzzer, an interpreter oracle, PHP, or a project application.
"""
import importlib.util
import os
from pathlib import Path
import tempfile
import unittest
from unittest import mock


SOURCE = Path(__file__).resolve().parents[1] / "scripts" / "quality.py"
SPEC = importlib.util.spec_from_file_location("quality_gate_wrapper", SOURCE)
quality = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(quality)


class LanguageGateTests(unittest.TestCase):
    def test_approved_legacy_root_requires_an_existing_nested_directory(self):
        with mock.patch.object(Path, "resolve", lambda path: path):
            with mock.patch.object(Path, "is_dir", return_value=True):
                nested = "/tmp/rustpy-work/quality/tmp"
                self.assertEqual(quality.allocated_temporary(nested), Path(nested))
                for rejected in ("/tmp", "/tmp/rustpy-work", "/tmp/unknown/quality"):
                    with self.assertRaises(ValueError):
                        quality.allocated_temporary(rejected)
            with mock.patch.object(Path, "is_dir", return_value=False):
                with self.assertRaises(ValueError):
                    quality.allocated_temporary("/tmp/rustpy-work/missing")

    def test_default_plans_are_native_php_and_do_not_mutate_stage_templates(self):
        self.assertIn("php", quality.stage_command("fuzz"))
        self.assertNotIn("python", quality.stage_command("fuzz"))
        self.assertIn("parser_sources", quality.stage_command("corpus"))
        self.assertNotIn("--features", quality.stage_command("qa"))
        quality.stage_command("fuzz", python=True)
        self.assertIn("php", quality.stage_command("fuzz"))

    def test_python_oracles_and_retained_harnesses_require_explicit_selection(self):
        for stage in ("oracle-valid", "oracle-mutation"):
            with self.assertRaisesRegex(ValueError, "explicit --python"):
                quality.stage_command(stage)
            command = quality.stage_command(stage, python=True)
            self.assertEqual(command[command.index("--features") + 1], "python")
            self.assertLess(command.index("--features"), command.index("--"))
        command = quality.stage_command("corpus", python=True)
        self.assertIn("python_parser_sources", command)
        self.assertNotIn("parser_sources", command)
        with self.assertRaisesRegex(ValueError, "applies to"):
            quality.stage_command("build", python=True)

    def test_default_corpus_admission_rejects_python_only_and_symlink_inputs(self):
        with tempfile.TemporaryDirectory(prefix="quality-wrapper-fixture-") as raw:
            root = Path(raw)
            (root / "example.py").write_text("pass\n", encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "regular .php"):
                quality.admitted_corpus(str(root))
            self.assertEqual(
                quality.admitted_corpus(str(root), quality.PYTHON_EXTENSIONS),
                [str(root)],
            )
            for extension in quality.PHP_EXTENSIONS:
                source = root / ("valid" + extension)
                source.write_text("<?php $value = 1;\n", encoding="utf-8")
                self.assertEqual(quality.admitted_corpus(str(root)), [str(root)])
                source.unlink()
            (root / "linked.php").symlink_to(root / "example.py")
            with self.assertRaises(ValueError):
                quality.admitted_corpus(str(root))
            # Isolate the empty-component contract from the independently
            # invalid corpus above: the first declared root must be valid.
            (root / "valid.php").write_text("<?php $value = 1;\n", encoding="utf-8")
            self.assertEqual(quality.admitted_corpus(str(root)), [str(root)])
            with self.assertRaisesRegex(ValueError, "empty corpus path component"):
                quality.admitted_corpus(str(root) + os.pathsep)

    def test_fuzzer_writes_only_isolated_first_corpus_and_artifact_directory(self):
        for python, target in ((False, "php"), (True, "python")):
            with tempfile.TemporaryDirectory(prefix="quality-wrapper-fixture-") as raw:
                gate = Path(raw)
                command = quality.fuzz_arguments(
                    quality.stage_command("fuzz", python=python), gate, python=python
                )
                arguments = command[command.index("--") + 1 :]
                self.assertEqual(arguments[0], str(gate / "fuzz-corpus"))
                self.assertEqual(
                    arguments[1], str(quality.ROOT / "qa/fuzz/corpus" / target)
                )
                self.assertIn(
                    "-artifact_prefix=" + str(gate / "fuzz-artifacts") + os.sep,
                    arguments,
                )
                self.assertTrue((gate / "fuzz-corpus").is_dir())

    def test_environment_preserves_shared_cache_and_caps_children(self):
        with tempfile.TemporaryDirectory(prefix="quality-wrapper-fixture-") as raw:
            gate = Path(raw)
            original = {
                "CARGO_TARGET_DIR": str(gate / "existing-target"),
                "CARGO_HOME": str(gate / "existing-cache"),
                "RUSTPHP_TRUST_ALL": "1",
            }
            result = quality.gate_environment(original, gate)
            for key in ("CARGO_BUILD_JOBS", "RAYON_NUM_THREADS", "RUST_TEST_THREADS"):
                self.assertEqual(result[key], "2")
            self.assertEqual(result["CARGO_HOME"], original["CARGO_HOME"])
            self.assertEqual(result["CARGO_NET_OFFLINE"], "true")
            self.assertEqual(result["RUSTUP_AUTO_INSTALL"], "0")
            self.assertNotIn("RUSTPHP_TRUST_ALL", result)
            self.assertEqual(result["TMPDIR"], str(gate))


if __name__ == "__main__":
    unittest.main()
