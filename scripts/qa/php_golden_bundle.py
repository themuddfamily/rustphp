#!/usr/bin/env python3
"""Builds a pinned golden corpus bundle for php_golden_ci.py (`--corpus-url`).

    python3 -I scripts/qa/php_golden_bundle.py \\
      --php /usr/bin/php --autoload <nikic v5.9.0 install>/vendor/autoload.php \\
      --corpus 'laravel/framework=https://github.com/laravel/framework@<40-hex>:<dir>' \\
      [--corpus ...] --out corpus.tar.gz

Each `--corpus NAME=SOURCE_URL@REVISION:DIR` adds the *.php files under DIR
(sorted, symlinks skipped) as `sources/<NAME>/<relative path>`. Files that
are not UTF-8 or that nikic/php-parser rejects are left out and counted in
the corpus notes. The oracle is the committed `nikic_dump.php` run by the
given PHP with the pinned nikic/php-parser (checked against its
`composer.lock`). The archive is deterministic (sorted members, zero mtimes
and owners), within the gate's limits, and its SHA-256 is printed.
Nothing from a corpus is executed.
"""
from __future__ import annotations

import argparse
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import tempfile

REPO = Path(__file__).resolve().parents[2]
DUMP = REPO / "crates/rustphp-syntax/examples/support/php/nikic_dump.php"
VERSION = "v5.9.0"
REFERENCE = "9e33da9553fe7786f0962b35f4e4ecf01be89def"
MAX_FILES = 50000
MAX_UNPACKED = 256 * 1024 * 1024
MAX_ARCHIVE = 128 * 1024 * 1024
SPEC = re.compile(r"(?P<name>[A-Za-z0-9_./-]+)=(?P<url>https://[^@\s]+)@(?P<ref>[0-9a-f]{40}):(?P<dir>.+)")


def require(condition: bool, message: str) -> None:
    if not condition:
        raise ValueError(message)


def pinned_nikic(autoload: Path) -> None:
    lock = json.loads((autoload.parent.parent / "composer.lock").read_text())
    found = [p for p in lock.get("packages", []) + lock.get("packages-dev", []) if p["name"] == "nikic/php-parser"]
    require(len(found) == 1 and found[0]["version"] == VERSION and found[0]["source"]["reference"] == REFERENCE,
            f"nikic/php-parser must be {VERSION} at {REFERENCE}")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--php", type=Path, required=True)
    parser.add_argument("--autoload", type=Path, required=True)
    parser.add_argument("--corpus", action="append", required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    pinned_nikic(args.autoload)
    require(not args.out.exists(), "--out must not exist")
    with tempfile.TemporaryDirectory(prefix="golden-bundle-") as temporary:
        stage = Path(temporary) / "bundle"
        stage.mkdir()
        corpora = []
        candidates = []
        for spec in args.corpus:
            match = SPEC.fullmatch(spec)
            require(match is not None, f"--corpus NAME=https://URL@40-hex:DIR expected, got {spec!r}")
            root = Path(match["dir"]).resolve()
            require(root.is_dir(), f"missing corpus directory {root}")
            skipped_encoding = 0
            files = 0
            for path in sorted(root.rglob("*.php")):
                if path.is_symlink() or not path.is_file():
                    continue
                data = path.read_bytes()
                try:
                    data.decode("utf-8")
                except UnicodeDecodeError:
                    skipped_encoding += 1
                    continue
                relative = Path("sources") / match["name"] / path.relative_to(root)
                target = stage / relative
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes(data)
                candidates.append((relative.as_posix(), match["name"]))
                files += 1
            corpora.append({"name": match["name"], "source_url": match["url"], "source_reference": match["ref"],
                            "candidates": files, "skipped_non_utf8": skipped_encoding})
        require(0 < len(candidates) <= MAX_FILES, f"1..{MAX_FILES} sources required, got {len(candidates)}")
        listing = Path(temporary) / "files.txt"
        listing.write_text("".join(f"{name}\n" for name, _ in candidates))
        raw = Path(temporary) / "raw.jsonl"
        subprocess.run([str(args.php), "-d", "memory_limit=4G", str(DUMP), str(args.autoload.resolve()), str(listing), str(raw)],
                       cwd=stage, check=True, stdin=subprocess.DEVNULL, timeout=3600)
        accepted = 0
        rejected = {c["name"]: 0 for c in corpora}
        owner = dict(candidates)
        sources = {}
        with raw.open(encoding="utf-8") as lines, (stage / "nikic.jsonl").open("x", encoding="utf-8") as oracle:
            for index, line in enumerate(lines):
                try:
                    record = json.loads(line)
                except json.JSONDecodeError:
                    # json_encode() failed (nesting deeper than 512): unusable oracle record.
                    record = {"path": candidates[index][0], "ok": False}
                path = record["path"]
                require(path == candidates[index][0], "oracle records out of order")
                if record.get("ok") is True:
                    oracle.write(json.dumps(record, ensure_ascii=False, separators=(",", ":")) + "\n")
                    sources[path] = hashlib.sha256((stage / path).read_bytes()).hexdigest()
                    accepted += 1
                else:
                    rejected[owner[path]] += 1
                    (stage / path).unlink()
        require(len(sources) + sum(rejected.values()) == len(candidates), "oracle did not report every source")
        for corpus in corpora:
            corpus["notes"] = (f"{corpus['candidates']} UTF-8 *.php candidates, {rejected[corpus['name']]} rejected by "
                               f"nikic/php-parser {VERSION} (or not JSON-encodable by the dumper) and omitted, "
                               f"{corpus['skipped_non_utf8']} non-UTF-8 omitted")
        manifest = {
            "format": "rustphp-php-golden-bundle-v1",
            "oracle": {"package": "nikic/php-parser", "version": VERSION, "source_reference": REFERENCE,
                       "path": "nikic.jsonl",
                       "sha256": hashlib.sha256((stage / "nikic.jsonl").read_bytes()).hexdigest()},
            "corpora": corpora,
            "sources": dict(sorted(sources.items())),
        }
        (stage / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
        members = sorted(p for p in stage.rglob("*") if p.is_file())
        unpacked = sum(p.stat().st_size for p in members)
        require(unpacked <= MAX_UNPACKED, f"bundle expands to {unpacked} bytes (> 256 MiB); use fewer sources")
        buffer = io.BytesIO()
        with gzip.GzipFile(fileobj=buffer, mode="wb", mtime=0, compresslevel=9) as gz, \
                tarfile.open(fileobj=gz, mode="w", format=tarfile.PAX_FORMAT) as tar:
            for path in members:
                info = tarfile.TarInfo(path.relative_to(stage).as_posix())
                info.size = path.stat().st_size
                info.mode, info.mtime, info.uid, info.gid, info.uname, info.gname = 0o644, 0, 0, 0, "", ""
                with path.open("rb") as stream:
                    tar.addfile(info, stream)
        data = buffer.getvalue()
        require(len(data) <= MAX_ARCHIVE, f"archive is {len(data)} bytes (> 128 MiB)")
        args.out.write_bytes(data)
    print(json.dumps({"archive": str(args.out), "sha256": hashlib.sha256(data).hexdigest(), "bytes": len(data),
                      "unpacked": unpacked, "sources": accepted, "corpora": corpora}, indent=2))


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, KeyError, json.JSONDecodeError, subprocess.SubprocessError) as error:
        raise SystemExit(f"golden bundle: {error}") from error
