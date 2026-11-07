"""Offline fixtures for php_corpus_prepare.py (no network, PHP or Composer)."""
import io
import json
from pathlib import Path
import sys
import tarfile
import tempfile
import unittest
from unittest import mock
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import php_corpus_prepare as prepare  # noqa: E402

REF = "1" * 40


def tarball(files):
    buffer = io.BytesIO()
    with tarfile.open(fileobj=buffer, mode="w:gz") as tar:
        for name, data in files.items():
            info = tarfile.TarInfo(f"php-src-{REF}/{name}")
            info.size = len(data)
            tar.addfile(info, io.BytesIO(data))
    return buffer.getvalue()


class PhptSections(unittest.TestCase):
    def test_file_fileeof_external_and_missing_sections(self):
        self.assertEqual(prepare.phpt_file_section(b"--TEST--\nx\n--FILE--\n<?php echo 1;\n--EXPECT--\n1\n"),
                         ("extracted", b"<?php echo 1;\n"))
        self.assertEqual(prepare.phpt_file_section(b"--TEST--\nx\n--FILEEOF--\n<?php echo 1;\n"),
                         ("extracted", b"<?php echo 1;"))
        self.assertEqual(prepare.phpt_file_section(b"--TEST--\nx\n--FILE_EXTERNAL--\nfiles/a.inc\n"),
                         ("omitted_external_file", None))
        self.assertEqual(prepare.phpt_file_section(b"--TEST--\nx\n--EXPECT--\n1\n"),
                         ("omitted_no_file_section", None))
        # CRLF section markers, and a later section name inside code is not a split.
        self.assertEqual(prepare.phpt_file_section(b"--TEST--\r\nx\r\n--FILE--\r\n<?php $a = '--X--';\r\n--EXPECT--\r\n"),
                         ("extracted", b"<?php $a = '--X--';\r\n"))


class PhpSrc(unittest.TestCase):
    def test_membership_rows_match_admission_schema(self):
        archive = tarball({
            "Zend/tests/a.phpt": b"--TEST--\na\n--FILE--\n<?php echo 1;\n--EXPECT--\n1\n",
            "ext/x/tests/b.phpt": b"--TEST--\nb\n--FILE_EXTERNAL--\nb.inc\n",
            "README.md": b"not a test",
        })
        with tempfile.TemporaryDirectory() as directory, mock.patch.object(prepare, "fetch", return_value=archive):
            out = Path(directory) / "php-src"
            provenance = prepare.prepare_php_src(REF, out)
            rows = [json.loads(line) for line in (out / "membership.jsonl").read_text().splitlines()]
            self.assertEqual(provenance["counts"], {"extracted": 1, "omitted_external_file": 1})
            extracted = next(r for r in rows if r["status"] == "extracted")
            self.assertEqual((out / extracted["output"]).read_bytes(), b"<?php echo 1;\n")
            self.assertEqual(extracted["source_sha256"], prepare.sha256(b"<?php echo 1;\n"))
            omitted = next(r for r in rows if r["status"] == "omitted_external_file")
            self.assertTrue((out / "original-phpt" / omitted["phpt"]).is_file())
            self.assertIn("original_sha256", omitted)
        with self.assertRaises(ValueError):
            prepare.prepare_php_src("main", Path(directory))


class Packagist(unittest.TestCase):
    def test_sources_and_licenses_are_retained_with_pins(self):
        buffer = io.BytesIO()
        with zipfile.ZipFile(buffer, "w") as bundle:
            bundle.writestr("vendor-pkg-abc/LICENSE", "MIT")
            bundle.writestr("vendor-pkg-abc/src/A.php", "<?php class A {}")
            bundle.writestr("vendor-pkg-abc/docs/readme.md", "skip")
        pins = [{"rank": 1, "package": "vendor/pkg", "version": "1.0.0", "reference": "abc", "url": "https://example.invalid/x.zip"}]
        with tempfile.TemporaryDirectory() as directory, mock.patch.object(prepare, "fetch", return_value=buffer.getvalue()):
            out = Path(directory) / "packagist"
            prepare.prepare_packagist(pins, out)
            rows = [json.loads(line) for line in (out / "retained.jsonl").read_text().splitlines()]
            self.assertEqual(sorted((r["kind"], r["path"]) for r in rows),
                             [("license", "vendor/pkg/LICENSE"), ("php", "vendor/pkg/src/A.php")])
            self.assertTrue(all(r["reference"] == "abc" and r["rank"] == 1 for r in rows))

    def test_unsafe_members_are_refused(self):
        with self.assertRaises(ValueError):
            prepare.safe_member("../evil.php", 0)
        with self.assertRaises(ValueError):
            prepare.safe_member("/abs.php", 0)


if __name__ == "__main__":
    unittest.main()
