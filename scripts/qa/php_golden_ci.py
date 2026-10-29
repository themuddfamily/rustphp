#!/usr/bin/env python3
"""Fail-closed CI adapter for fixed and SHA-pinned PHP parser golden corpora.

The existing php_golden example prints differences but exits zero. This adapter
validates every declared source and rejects any non-perfect summary, skipped
file or missing input. It never executes PHP from a corpus.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import shutil
import subprocess
import tarfile
import tempfile
import urllib.parse
import urllib.request

REPO = Path(__file__).resolve().parents[2]
FIXED = REPO / "qa/php-corpus/golden-fixtures.json"
GOLDENS = REPO / "crates/rustphp-syntax/examples/support/php/goldens"
TOOLCHAIN = "1.95.0"
MAX_ARCHIVE = 128 * 1024 * 1024
MAX_UNPACKED = 256 * 1024 * 1024
MAX_FILES = 50000
HEX = re.compile(r"[0-9a-f]{64}")
SUMMARY = re.compile(
    r"valid files: (\d+), identical ASTs: (\d+) \([\d.]+%\), mismatched: (\d+), "
    r"lowering failed: (\d+), rejected by us: (\d+); lossy CSTs: (\d+); "
    r"nikic-rejected: (\d+) \(we reject (\d+)\); skipped non-UTF-8: (\d+)"
)


def require(condition: bool, message: str) -> None:
    if not condition:
        raise ValueError(message)


def relative(value: str) -> PurePosixPath:
    require(isinstance(value, str) and len(value) <= 1024, "invalid corpus path")
    path = PurePosixPath(value)
    require(value and not path.is_absolute() and ".." not in path.parts
            and "\\" not in value and "\0" not in value, "unsafe corpus path")
    return path


def digest(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def checked_json(path: Path) -> dict:
    require(path.is_file() and path.stat().st_size <= MAX_UNPACKED, f"missing/oversized manifest: {path}")
    result = json.loads(path.read_text(encoding="utf-8"))
    require(isinstance(result, dict), "manifest must be an object")
    return result


def fixed_inputs() -> int:
    manifest = checked_json(FIXED)
    require(manifest["format"] == "rustphp-fixed-php-goldens-v1", "unknown fixed manifest format")
    require(manifest["oracle"]["package"] == "nikic/php-parser"
            and manifest["oracle"]["version"] == "v5.9.0"
            and manifest["oracle"]["source_reference"] == "9e33da9553fe7786f0962b35f4e4ecf01be89def",
            "fixed oracle provenance changed; review and regenerate explicitly")
    expected_artifacts = {str(path.relative_to(REPO)) for path in GOLDENS.glob("*.php")}
    expected_artifacts.update({
        str((GOLDENS / "nikic.jsonl").relative_to(REPO)),
        "crates/rustphp-syntax/examples/support/php/nikic_dump.php",
        "crates/rustphp-syntax/examples/support/php_nikic.rs",
    })
    require(set(manifest["artifacts"]) == expected_artifacts, "every fixed source/oracle/normalizer must have an artifact hash")
    for filename, checksum in manifest["artifacts"].items():
        path = REPO / relative(filename)
        require(HEX.fullmatch(checksum) is not None and digest(path) == checksum, f"fixed artifact changed: {filename}")
    records = [json.loads(line) for line in (GOLDENS / "nikic.jsonl").read_text().splitlines() if line.strip()]
    names = [record["path"] for record in records]
    require(len(names) == len(set(names)) == manifest["expected_files"] == 21, "fixed golden count must agree with the Rust test")
    require(set(names) == {path.name for path in GOLDENS.glob("*.php")}, "unlisted or missing PHP golden")
    for record in records:
        require(record.get("ok") is True and "ast" in record, "fixed oracle must contain only accepted ASTs")
        path = GOLDENS / relative(record["path"])
        require(path.is_file(), f"missing golden: {path}")
        path.read_text(encoding="utf-8")
    print(f"Fixed corpus: {len(records)} pinned nikic AST/round-trip fixtures", flush=True)
    return len(records)


def run(arguments: list[str], *, capture: bool = False) -> str:
    print("+ " + " ".join(arguments), flush=True)
    result = subprocess.run(arguments, cwd=REPO, check=True, text=True,
                            stdout=subprocess.PIPE if capture else None,
                            stderr=subprocess.STDOUT if capture else None)
    if capture:
        print(result.stdout, end="", flush=True)
    return result.stdout if capture else ""


class HttpsOnlyRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, request, response, code, message, headers, new_url):
        parsed = urllib.parse.urlsplit(new_url)
        require(parsed.scheme == "https" and parsed.hostname and not parsed.username
                and not parsed.password, "bundle redirect must remain credential-free HTTPS")
        return super().redirect_request(request, response, code, message, headers, new_url)


def download(url: str, checksum: str, destination: Path) -> None:
    parsed = urllib.parse.urlsplit(url)
    require(parsed.scheme == "https" and parsed.hostname and not parsed.username
            and not parsed.password and not parsed.fragment, "bundle URL must be credential-free HTTPS")
    require(HEX.fullmatch(checksum) is not None, "bundle SHA-256 must be 64 lowercase hex digits")
    request = urllib.request.Request(url, headers={"User-Agent": "RustPHP-golden-CI"})
    # urllib verifies TLS with the platform trust store; never disable checking.
    with urllib.request.build_opener(HttpsOnlyRedirect()).open(request, timeout=30) as response, destination.open("xb") as target:
        require(urllib.parse.urlsplit(response.url).scheme == "https", "bundle redirect downgraded TLS")
        total = 0
        while chunk := response.read(1024 * 1024):
            total += len(chunk)
            require(total <= MAX_ARCHIVE, "corpus archive exceeds 128 MiB")
            target.write(chunk)
    require(digest(destination) == checksum, "corpus archive SHA-256 mismatch")
    print(f"Corpus archive SHA-256 verified: {checksum}", flush=True)


def unpack(archive: Path, destination: Path) -> None:
    total = 0
    seen = set()
    with tarfile.open(archive, "r:gz") as bundle:
        for member in bundle:
            name = relative(member.name)
            require(name not in seen, "duplicate corpus archive entry")
            seen.add(name)
            require(len(seen) <= MAX_FILES + 1024, "too many archive entries")
            if member.isdir():
                continue
            require(member.isfile(), "corpus archives cannot contain links/devices")
            total += member.size
            require(total <= MAX_UNPACKED, "corpus expands beyond 256 MiB")
            path = destination / name
            path.parent.mkdir(parents=True, exist_ok=True)
            source = bundle.extractfile(member)
            require(source is not None, "unreadable archive entry")
            with source, path.open("xb") as target:
                shutil.copyfileobj(source, target, length=1024 * 1024)


def larger_inputs(root: Path, rewritten: Path) -> int:
    manifest = checked_json(root / "manifest.json")
    require(manifest["format"] == "rustphp-php-golden-bundle-v1", "unknown bundle format")
    oracle = manifest["oracle"]
    require(oracle["package"] == "nikic/php-parser" and oracle["version"] == "v5.9.0"
            and oracle["source_reference"] == "9e33da9553fe7786f0962b35f4e4ecf01be89def",
            "bundle oracle must pin nikic/php-parser v5.9.0 and its source commit")
    require(manifest.get("corpora"), "bundle must record upstream corpus provenance")
    for corpus in manifest["corpora"]:
        require(corpus.get("name") and corpus.get("source_url")
                and re.fullmatch(r"[0-9a-f]{40}", corpus.get("source_reference", "")),
                "each corpus requires a source URL and immutable 40-hex upstream revision")
    oracle_path = root / relative(oracle["path"])
    require(HEX.fullmatch(oracle["sha256"]) is not None and digest(oracle_path) == oracle["sha256"], "oracle hash mismatch")
    sources = manifest["sources"]
    require(isinstance(sources, dict) and 0 < len(sources) <= MAX_FILES, "corpus must declare 1..50000 sources")
    records = []
    seen = set()
    with oracle_path.open(encoding="utf-8") as lines:
        for line in lines:
            if not line.strip():
                continue
            record = json.loads(line)
            name = record["path"]
            require(name not in seen and name in sources, "duplicate/unmanifested oracle source")
            seen.add(name)
            path = root / relative(name)
            require(path.suffix == ".php" and path.is_file(), "every oracle source must exist as PHP")
            require(HEX.fullmatch(sources[name]) is not None and digest(path) == sources[name], f"source hash mismatch: {name}")
            # Prevent the driver silently skipping non-UTF-8 or nikic-rejected files.
            path.read_text(encoding="utf-8")
            require(record.get("ok") is True and "ast" in record, "only nikic-accepted UTF-8 sources belong in this gate")
            record["path"] = str(path)
            records.append(record)
    require(seen == set(sources), "every manifest source must have exactly one oracle record")
    with rewritten.open("x", encoding="utf-8") as output:
        for record in records:
            output.write(json.dumps(record, ensure_ascii=False) + "\n")
    print(f"Optional corpus: {len(records)} hash-checked sources; provenance={manifest['corpora']}", flush=True)
    return len(records)


def perfect_summary(output: str, expected: int) -> None:
    summaries = SUMMARY.findall(output)
    require(len(summaries) == 1, "missing or ambiguous parser summary")
    total, matched, *failures = map(int, summaries[0])
    require(total == matched == expected and all(value == 0 for value in failures),
            "golden corpus failed: mismatch, rejection, lowering failure, lossy CST, skip or incomplete work")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check-inputs", action="store_true", help="validate fixed manifest only; no Cargo or network")
    parser.add_argument("--install-toolchain", action="store_true", help="explicit CI provisioning of Rust 1.95.0")
    parser.add_argument("--corpus-url", default="")
    parser.add_argument("--corpus-sha256", default="")
    args = parser.parse_args()
    require(bool(args.corpus_url) == bool(args.corpus_sha256), "optional corpus URL and SHA-256 must be supplied together")
    fixed_inputs()
    if args.check_inputs:
        require(not args.corpus_url and not args.install_toolchain, "input-only mode does not provision or download")
        return
    require(len(os.sched_getaffinity(0)) <= 2 and os.nice(0) >= 10, "run through php-golden.sh to enforce CPU affinity/priority")
    require(all(os.environ.get(key) == "2" for key in ("CARGO_BUILD_JOBS", "RAYON_NUM_THREADS", "RUST_TEST_THREADS")), "resource caps must all be two")
    if args.install_toolchain:
        run(["rustup", "toolchain", "install", TOOLCHAIN, "--profile", "minimal", "--no-self-update"])
    cargo = ["cargo", f"+{TOOLCHAIN}"]
    fixed_output = run(cargo + ["test", "--locked", "-p", "rustphp-syntax", "--no-default-features", "--example", "php_golden", "--jobs", "2", "--", "tests::fixed_goldens_match_nikic", "--exact", "--test-threads=2"], capture=True)
    require(re.search(r"test result: ok\. 1 passed; 0 failed;", fixed_output) is not None, "fixed golden Rust test did not execute exactly once")
    if args.corpus_url:
        with tempfile.TemporaryDirectory(prefix="golden-", dir=os.environ["TMPDIR"]) as temporary:
            root = Path(temporary)
            archive = root / "corpus.tar.gz"
            download(args.corpus_url, args.corpus_sha256, archive)
            corpus = root / "corpus"
            corpus.mkdir()
            unpack(archive, corpus)
            oracle = root / "oracle.jsonl"
            expected = larger_inputs(corpus, oracle)
            output = run(cargo + ["run", "--locked", "-p", "rustphp-syntax", "--no-default-features", "--example", "php_golden", "--jobs", "2", "--", str(oracle), "--show", "10"], capture=True)
            perfect_summary(output, expected)


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, OSError, json.JSONDecodeError, subprocess.CalledProcessError) as error:
        raise SystemExit(f"PHP golden gate: {error}") from error
