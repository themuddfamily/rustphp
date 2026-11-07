"""Fake-tool fixtures: no PHP, nikic, native parser, network or Cargo invocation."""
import hashlib
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

SPEC = importlib.util.spec_from_file_location("php_corpus_admission", Path(__file__).with_name("php_corpus_admission.py"))
admission = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(admission)


class FakeTools:
    identity = {"version": admission.VERSION, "source_reference": admission.REFERENCE,
                "php_version_id": 80400, "oracle_php_version_id": 80500}

    def __init__(self, reject=(), lint="accepted", oracle_error=None):
        self.reject = set(reject)
        self.lint_status = lint
        self.oracle_error = oracle_error
        self.oracle_inputs = []

    def oracle(self, paths, directory):
        self.oracle_inputs.extend(path.read_bytes() for path in paths)
        if self.oracle_error:
            return {}, {"status": self.oracle_error}
        return {str(path): {"path": str(path), "ok": path.read_bytes() not in self.reject,
                            "ast": ["fixture"], "error": "independent rejection"}
                for path in paths}, {"status": "completed", "exit_code": 0}

    def lint(self, path):
        return {"status": self.lint_status, "stdout": "fixture lint result"}


class AdmissionTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.source = self.root / "source"
        self.source.mkdir()
        self.manifest = self.root / "membership.jsonl"

    def existing(self, name, data, expected=None):
        (self.source / name).write_bytes(data)
        return {"root": str(self.source), "path": name, "size": len(data),
                "sha256": expected or hashlib.sha256(data).hexdigest()}

    def run_admission(self, rows, tools=None):
        self.manifest.write_text("".join(json.dumps(row) + "\n" for row in rows))
        summary = admission.admit([self.manifest], self.root / "run", tools or FakeTools())
        outcomes = [json.loads(line) for line in (self.root / "run/outcomes.jsonl").read_text().splitlines()]
        return summary, outcomes

    def test_oracle_admits_newer_php_despite_older_lint_rejection_and_preserves_exact_bytes(self):
        data = b"<?php /* PHP8.5 fixture */ echo 1;\r\n"
        tools = FakeTools(lint="rejected_by_configured_php")
        summary, rows = self.run_admission([self.existing("new.php", data)], tools)
        self.assertTrue(summary["complete"])
        self.assertEqual(summary["counts"], {"admitted": 1})
        self.assertEqual(rows[0]["lint"]["status"], "rejected_by_configured_php")
        self.assertEqual(Path(rows[0]["admitted_path"]).read_bytes(), data)
        self.assertEqual(tools.oracle_inputs, [data])

    def test_changed_hash_never_reaches_either_oracle_or_admitted_sources(self):
        tools = FakeTools()
        summary, rows = self.run_admission([self.existing("changed.php", b"<?php newVersion();", "0" * 64)], tools)
        self.assertFalse(summary["complete"])
        self.assertEqual(rows[0]["outcome"], "hash_mismatch")
        self.assertEqual(tools.oracle_inputs, [])
        self.assertEqual(summary["batches"], [])

    def test_rejections_encoding_oversize_and_negative_heuristic_are_independent_outcomes(self):
        valid = b"<?php echo 1;"
        negative = b"<?php broken("
        rows = [self.existing("valid.php", valid), self.existing("negative.php", negative),
                self.existing("encoded.php", b"<?php /*\xff*/"), self.existing("large.php", b"x" * 20)]
        with patch.object(admission, "MAX_FILE", 16):
            summary, outcomes = self.run_admission(rows, FakeTools(reject=[negative]))
        self.assertEqual(summary["counts"], {"admitted": 1, "oracle_rejected": 1, "non_utf8": 1, "oversize": 1})
        self.assertEqual(len(outcomes), 4)

    def test_magento_and_php_src_schemas_preserve_omissions_and_classify_not_heuristic(self):
        data = b"<?php echo 1;"
        (self.root / "retained.php").write_bytes(data)
        originals = self.root / "original-phpt"
        originals.mkdir()
        original = b"--TEST--\nexternal\n--FILE_EXTERNAL--\nabsent.php\n"
        (originals / "external.phpt").write_bytes(original)
        rows = [
            {"status": "retained", "output": "retained.php", "bytes": len(data), "sha256": admission.digest(data)},
            {"status": "extracted", "output": "retained.php", "phpt": "negative.phpt", "negative_looking": True,
             "source_bytes": len(data), "source_sha256": admission.digest(data)},
            {"status": "omitted_external_file", "phpt": "external.phpt", "original_bytes": len(original),
             "original_sha256": admission.digest(original)},
        ]
        summary, outcomes = self.run_admission(rows)
        self.assertEqual(summary["counts"], {"admitted": 2, "omitted_external_file": 1})
        self.assertTrue(next(row for row in outcomes if row["id"] == 2)["membership"]["negative_looking"])

    def test_packagist_php_and_license_accounting_uses_manifest_parent_by_default(self):
        data = b"<?php echo 1;"
        license_data = b"license fixture"
        (self.root / "source.php").write_bytes(data)
        (self.root / "LICENSE").write_bytes(license_data)
        rows = [{"kind": kind, "rank": 1, "package": "vendor/package", "path": path,
                 "size": len(value), "sha256": admission.digest(value)}
                for kind, path, value in [("php", "source.php", data), ("license", "LICENSE", license_data)]]
        tools = FakeTools()
        summary, outcomes = self.run_admission(rows, tools)
        self.assertEqual(summary["counts"], {"license": 1, "admitted": 1})
        self.assertEqual(tools.oracle_inputs, [data])
        self.assertEqual(next(row for row in outcomes if row["outcome"] == "license")["membership"]["package"], "vendor/package")

    def test_packagist_license_hash_is_verified_without_reaching_oracles(self):
        data = b"license fixture"
        (self.root / "LICENSE").write_bytes(data)
        row = {"kind": "license", "path": "LICENSE", "size": len(data), "sha256": "0" * 64}
        tools = FakeTools()
        summary, outcomes = self.run_admission([row], tools)
        self.assertEqual(summary["counts"], {"hash_mismatch": 1})
        self.assertFalse(summary["complete"])
        self.assertEqual(tools.oracle_inputs, [])
        self.assertNotIn("lint", outcomes[0])

    def test_packagist_nested_batch_requires_explicit_common_root_and_confines_paths(self):
        data = b"<?php echo 1;"
        (self.root / "source.php").write_bytes(data)
        batches = self.root / "combined-source-batches"
        batches.mkdir()
        manifest = batches / "batch-0001.jsonl"
        rows = [{"kind": "php", "rank": 1, "package": "vendor/package", "path": path,
                 "size": len(data), "sha256": admission.digest(data)}
                for path in ["source.php", "../source.php", str(self.root / "source.php")]]
        manifest.write_text("".join(json.dumps(row) + "\n" for row in rows))
        tools = FakeTools()
        summary = admission.admit([manifest], self.root / "run", tools, packagist_root=self.root)
        self.assertEqual(summary["counts"], {"input_error": 2, "admitted": 1})
        self.assertFalse(summary["complete"])
        self.assertEqual(tools.oracle_inputs, [data])

    def test_timeout_and_output_errors_are_preserved_and_cannot_be_admitted(self):
        summary, rows = self.run_admission([self.existing("a.php", b"<?php echo 1;")], FakeTools(oracle_error="timeout"))
        self.assertFalse(summary["complete"])
        self.assertEqual(summary["batches"], [])
        self.assertEqual(rows[0]["oracle_execution"]["status"], "timeout")

    def test_one_unencodable_ast_is_isolated_instead_of_failing_its_group(self):
        class Unencodable(FakeTools):
            def oracle(self, paths, directory):
                if any(path.read_bytes() == b"<?php deep();" for path in paths):
                    return {}, {"status": "oracle_output_error", "exit_code": 0, "error": "Expecting value"}
                return super().oracle(paths, directory)
        summary, rows = self.run_admission([self.existing("a.php", b"<?php echo 1;"),
                                            self.existing("b.php", b"<?php deep();"),
                                            self.existing("c.php", b"<?php echo 3;")], Unencodable())
        self.assertEqual([r["outcome"] for r in rows], ["admitted", "oracle_unencodable", "admitted"])
        self.assertTrue(summary["complete"])
        self.assertEqual(summary["batches"][0]["files"], 2)

    def test_lint_timeout_keeps_oracle_proof_but_marks_crosscheck_incomplete(self):
        summary, rows = self.run_admission([self.existing("a.php", b"<?php echo 1;")], FakeTools(lint="timeout"))
        self.assertFalse(summary["complete"])
        self.assertEqual(summary["counts"], {"admitted": 1})
        self.assertEqual(summary["lint_outcomes"], {"timeout": 1})

    def test_byte_budget_splits_exact_membership(self):
        rows = [self.existing(f"{i}.php", b"<?php echo 1;") for i in range(5)]
        with patch.object(admission, "MAX_BATCH_FILES", 2), patch.object(admission, "MAX_BATCH_BYTES", 20):
            summary, outcomes = self.run_admission(rows)
        self.assertEqual([b["files"] for b in summary["batches"]], [1] * 5)
        self.assertEqual(len({r["admitted_path"] for r in outcomes}), 5)

    def test_file_budget_splits_exact_membership(self):
        rows = [self.existing(f"{i}.php", b"<?php echo 1;") for i in range(5)]
        with patch.object(admission, "MAX_BATCH_FILES", 2):
            summary, outcomes = self.run_admission(rows)
        self.assertEqual([b["files"] for b in summary["batches"]], [2, 2, 1])
        self.assertEqual(len(outcomes), 5)

    def test_source_symlink_is_rejected(self):
        row = self.existing("a.php", b"<?php echo 1;")
        (self.source / "link.php").symlink_to(self.source / "a.php")
        row["path"] = "link.php"
        summary, outcomes = self.run_admission([row])
        self.assertFalse(summary["complete"])
        self.assertEqual(outcomes[0]["outcome"], "input_error")

    def test_manifest_row_budget_marks_run_incomplete_instead_of_truncating_success(self):
        rows = [self.existing(f"{i}.php", b"<?php echo 1;") for i in range(2)]
        with patch.object(admission, "MAX_ROWS", 1):
            summary, _ = self.run_admission(rows)
        self.assertFalse(summary["complete"])
        self.assertIn("row budget", (self.root / "run/incomplete.txt").read_text())

    def test_existing_output_is_never_reused(self):
        row = self.existing("a.php", b"<?php echo 1;")
        self.run_admission([row])
        with self.assertRaises(FileExistsError):
            admission.admit([self.manifest], self.root / "run", FakeTools())

    def test_real_helper_contract_rejects_duplicate_or_missing_output_records(self):
        source = self.source / "a.php"
        source.write_text("<?php echo 1;")
        tools = admission.Tools.__new__(admission.Tools)
        tools.php = ["fake-no-process"]
        tools.autoload = self.root / "autoload.php"
        tools.directory = self.root
        work = self.root / "oracle"
        work.mkdir()
        def fake_process(command, cwd, seconds, watched):
            row = {"path": str(source), "ok": True, "ast": []}
            watched.write_text(json.dumps(row) + "\n" + json.dumps(row) + "\n")
            return {"status": "completed", "exit_code": 0}
        with patch.object(admission, "run_bounded", fake_process):
            rows, execution = tools.oracle([source], work)
        self.assertEqual(rows, {})
        self.assertEqual(execution["status"], "oracle_output_error")
        self.assertIn("duplicate", execution["error"])

    def test_authoritative_metadata_is_required_and_both_records_must_match(self):
        vendor = self.root / "vendor"
        composer = vendor / "composer"
        composer.mkdir(parents=True)
        autoload = vendor / "autoload.php"
        autoload.write_text("<?php")
        with self.assertRaises((ValueError, OSError)):
            admission.pinned_install(autoload)
        package = {"name": "nikic/php-parser", "version": admission.VERSION,
                   "source": {"reference": admission.REFERENCE}, "install-path": "../nikic/php-parser"}
        factory = vendor / "nikic/php-parser/lib/PhpParser/ParserFactory.php"
        factory.parent.mkdir(parents=True)
        factory.write_text("<?php // fixture metadata, never loaded")
        (self.root / "composer.lock").write_text(json.dumps({"packages": [package]}))
        (composer / "installed.json").write_text(json.dumps({"packages": [package]}))
        self.assertEqual(admission.pinned_install(autoload)["source_reference"], admission.REFERENCE)
        package["source"]["reference"] = "0" * 40
        (composer / "installed.json").write_text(json.dumps({"packages": [package]}))
        with self.assertRaisesRegex(ValueError, "reference pin mismatch"):
            admission.pinned_install(autoload)


if __name__ == "__main__":
    unittest.main()
