#!/usr/bin/env python3
"""Independently admit hash-pinned PHP sources; never execute corpus PHP."""
from __future__ import annotations

import argparse
from collections import Counter
import hashlib
import json
import os
from pathlib import Path
import re
import resource
import selectors
import signal
import subprocess
import time

REPO = Path(__file__).resolve().parents[2]
HELPER = REPO / "crates/rustphp-syntax/examples/support/php/nikic_dump.php"
FIXED = REPO / "qa/php-corpus/golden-fixtures.json"
VERSION = "v5.9.0"
REFERENCE = "9e33da9553fe7786f0962b35f4e4ecf01be89def"
MAX_FILE = 2 * 1024 * 1024
MAX_BATCH_FILES = 4096
MAX_BATCH_BYTES = 64 * 1024 * 1024
MAX_ROWS = 100_000
MAX_INPUT_BYTES = 1024 * 1024 * 1024
MAX_LINE = 128 * 1024
MAX_PROCESS_OUTPUT = 1024 * 1024
MAX_ORACLE_OUTPUT = 64 * 1024 * 1024
EXTENSIONS = {".php", ".phtml", ".inc"}
HEX = re.compile(r"[a-f0-9]{64}\Z")


def require(value, message):
    if not value:
        raise ValueError(message)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def safe_relative(value):
    require(isinstance(value, str) and value and len(value) <= 4096, "invalid relative path")
    require(not any(c in value for c in "\0\r\n\\"), "unsafe path characters")
    path = Path(value)
    require(not path.is_absolute() and ".." not in path.parts, "path escapes its source root")
    return path


def regular(path):
    """Reject source symlinks, including intermediate directory components."""
    require(path.is_absolute(), "absolute source path required")
    for part in [path, *path.parents]:
        require(not part.is_symlink(), f"symlink source component: {part}")
    require(path.is_file(), f"not a regular source file: {path}")


def read_bounded(path, maximum):
    regular(path)
    with path.open("rb") as stream:
        data = stream.read(maximum + 1)
    require(len(data) <= maximum, f"file exceeds {maximum} bytes: {path}")
    return data


def json_file(path, maximum=16 * 1024 * 1024):
    return json.loads(read_bounded(path, maximum))


def child_limits():
    # Hard cap regular-file output even between parent polling intervals.
    resource.setrlimit(resource.RLIMIT_FSIZE, (MAX_ORACLE_OUTPUT, MAX_ORACLE_OUTPUT))


def run_bounded(command, cwd, seconds, watched=None):
    """Bound pipes and oracle file; retire the entire owned process group."""
    result = {"command": [str(p) for p in command], "status": "error"}
    process = None
    selector = selectors.DefaultSelector()
    buffers = {"stdout": bytearray(), "stderr": bytearray()}
    try:
        process = subprocess.Popen(command, cwd=cwd, stdin=subprocess.DEVNULL,
                                   stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                   start_new_session=True, preexec_fn=child_limits,
                                   env={**os.environ, "PHP_INI_SCAN_DIR": ""})
        for name in buffers:
            stream = getattr(process, name)
            os.set_blocking(stream.fileno(), False)
            selector.register(stream, selectors.EVENT_READ, name)
        deadline = time.monotonic() + seconds
        status = "completed"
        while selector.get_map() or process.poll() is None:
            if time.monotonic() >= deadline:
                status = "timeout"
                break
            if watched and watched.exists() and watched.stat().st_size > MAX_ORACLE_OUTPUT:
                status = "output_limit"
                break
            for key, _ in selector.select(timeout=0.05):
                chunk = os.read(key.fd, 65536)
                if not chunk:
                    selector.unregister(key.fileobj)
                    continue
                buffer = buffers[key.data]
                room = MAX_PROCESS_OUTPUT - len(buffer)
                buffer.extend(chunk[:max(room, 0)])
                if len(chunk) > room:
                    status = "output_limit"
                    break
            if status != "completed":
                break
        result["status"] = status
    except (OSError, ValueError) as error:
        result["error"] = str(error)
    finally:
        # This also reaps children that inherited a pipe after the PHP parent exited.
        if process:
            try:
                os.killpg(process.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            process.wait()
            result["exit_code"] = process.returncode
            process.stdout.close()
            process.stderr.close()
        selector.close()
    result.update({name: bytes(value).decode("utf-8", "replace") for name, value in buffers.items()})
    return result


def pinned_install(autoload):
    """Require lock AND installed metadata; no unverifiable version assertions."""
    autoload = autoload.absolute()
    regular(autoload)
    vendor = autoload.parent
    require(autoload.name == "autoload.php", "expected Composer vendor/autoload.php")
    lock_path = vendor.parent / "composer.lock"
    installed_path = vendor / "composer/installed.json"
    lock = json_file(lock_path)
    installed = json_file(installed_path)
    if isinstance(installed, dict):
        installed = installed.get("packages")
    require(isinstance(installed, list), "unrecognized Composer installed metadata")
    locked = lock.get("packages", []) + lock.get("packages-dev", [])
    def package(rows):
        found = [p for p in rows if p.get("name") == "nikic/php-parser"]
        require(len(found) == 1, "exactly one nikic/php-parser record required")
        p = found[0]
        require(p.get("version", "").lstrip("v") == VERSION.lstrip("v"), "nikic version pin mismatch")
        require(p.get("source", {}).get("reference") == REFERENCE, "nikic source reference pin mismatch")
        return p
    package(locked)
    actual = package(installed)
    install_path = actual.get("install-path")
    require(isinstance(install_path, str), "installed metadata lacks authoritative install-path")
    package_root = (installed_path.parent / install_path).resolve()
    factory = package_root / "lib/PhpParser/ParserFactory.php"
    regular(factory)
    fixed = json_file(FIXED)
    helper_hash = fixed["artifacts"][str(HELPER.relative_to(REPO))]
    require(digest(read_bounded(HELPER, MAX_FILE)) == helper_hash, "pinned nikic helper hash changed")
    return {"version": VERSION, "source_reference": REFERENCE,
            "lock_sha256": digest(read_bounded(lock_path, 16 * 1024 * 1024)),
            "installed_sha256": digest(read_bounded(installed_path, 16 * 1024 * 1024)),
            "factory": str(factory.resolve()), "factory_sha256": digest(read_bounded(factory, MAX_FILE)),
            "helper_sha256": helper_hash}


class Tools:
    def __init__(self, php, autoload, extensions, directory):
        require(php.is_absolute(), "--php must be an absolute configured executable")
        configured_php = str(php)
        php = php.resolve(strict=True)  # /usr/bin/php commonly uses alternatives symlinks.
        regular(php)
        self.php = [str(php), "-n"]
        for extension in extensions:
            require(re.fullmatch(r"[A-Za-z][A-Za-z0-9_]*", extension), "extension must be a module name")
            self.php += ["-d", "extension=" + extension]
        self.php += ["-d", "short_open_tag=1"]
        self.autoload = autoload.absolute()
        self.directory = directory
        self.identity = pinned_install(self.autoload)
        # Trusted provisioning code only. Corpus files are never required/included.
        probe = r'''require $argv[1]; echo json_encode([
          'php_version'=>PHP_VERSION,'php_version_id'=>PHP_VERSION_ID,
          'php_binary'=>PHP_BINARY,'mbstring'=>function_exists('mb_check_encoding'),
          'factory'=>(new ReflectionClass(PhpParser\ParserFactory::class))->getFileName(),
          'oracle_php_version_id'=>PhpParser\PhpVersion::getNewestSupported()->id]);'''
        result = run_bounded(self.php + ["-r", probe, str(self.autoload)], directory, 10)
        require(result["status"] == "completed" and result.get("exit_code") == 0,
                "oracle/PHP identity probe failed: " + json.dumps(result))
        identity = json.loads(result["stdout"])
        require(identity.get("mbstring") is True, "nikic helper needs mbstring; provision it or pass --extension mbstring")
        require(identity.get("factory") and str(Path(identity["factory"]).resolve()) == self.identity["factory"],
                "autoload resolves a different nikic installation")
        require(isinstance(identity.get("php_version_id"), int)
                and isinstance(identity.get("oracle_php_version_id"), int), "missing PHP/oracle language identity")
        self.identity.update(identity)
        self.identity["configured_php"] = configured_php
        self.identity["php_sha256"] = digest(read_bounded(php, 128 * 1024 * 1024))

    def lint(self, path):
        result = run_bounded(self.php + ["-l", str(path)], self.directory, 10)
        if result["status"] == "completed":
            result["status"] = "accepted" if result["exit_code"] == 0 else "rejected_by_configured_php"
        return result

    def oracle(self, paths, directory):
        listing = directory / "files.txt"
        output = directory / "oracle.jsonl"
        listing.write_text("".join(str(path) + "\n" for path in paths), encoding="utf-8")
        result = run_bounded(self.php + [str(HELPER), str(self.autoload), str(listing), str(output)],
                             self.directory, 120, output)
        if result["status"] != "completed" or result.get("exit_code") != 0:
            return {}, result
        try:
            records = {}
            data = read_bounded(output, MAX_ORACLE_OUTPUT)
            for line in data.splitlines():
                row = json.loads(line)
                require(isinstance(row, dict) and isinstance(row.get("ok"), bool), "malformed oracle record")
                require(row.get("path") in {str(path) for path in paths}, "unexpected oracle path")
                require(row["path"] not in records, "duplicate oracle path")
                require((row["ok"] and "ast" in row) or (not row["ok"] and isinstance(row.get("error"), str)),
                        "oracle record lacks AST/error")
                records[row["path"]] = row
            require(len(records) == len(paths), "missing oracle result")
            return records, result
        except (OSError, ValueError, KeyError, RecursionError) as error:
            result["status"] = "oracle_output_error"
            result["error"] = str(error)
            return {}, result


def inputs(manifests):
    count = 0
    for manifest in manifests:
        regular(manifest)
        with manifest.open("rb") as stream:
            while True:
                line = stream.readline(MAX_LINE + 1)
                if not line:
                    break
                require(len(line) <= MAX_LINE, "manifest record exceeds 128 KiB")
                count += 1
                require(count <= MAX_ROWS, "manifest row budget exceeded")
                row = json.loads(line)
                require(isinstance(row, dict), "manifest row must be an object")
                yield manifest, row


def source_record(manifest, row, packagist_root=None):
    if "kind" in row:
        require(row["kind"] in ("php", "license"), "unsupported Packagist input kind")
        require(not any(key in row for key in ("root", "status", "output")), "ambiguous Packagist schema")
        base = packagist_root if packagist_root is not None else manifest.parent
        require(base.is_absolute() and base.is_dir(), "Packagist source root must be an existing absolute directory")
        return (base / safe_relative(row["path"]), row["size"], row["sha256"],
                "license" if row["kind"] == "license" else None)
    if row.get("status") in ("omitted_external_file", "omitted_no_file_section"):
        # Keep the PHPT omission and verify the retained original, not external PHP.
        source = manifest.parent / "original-phpt" / safe_relative(row["phpt"])
        return source, row["original_bytes"], row["original_sha256"], row["status"]
    if "output" in row:
        require(row.get("status") in ("retained", "extracted"), "unsupported membership status")
        return (manifest.parent / safe_relative(row["output"]),
                row.get("source_bytes", row.get("bytes")),
                row.get("source_sha256", row.get("sha256")), None)
    require("status" not in row, "unsupported membership omission/status")
    root = Path(row["root"])
    require(root.is_absolute(), "existing source root must be absolute")
    return root / safe_relative(row["path"]), row["size"], row["sha256"], None


def admit(manifests, output, tools, packagist_root=None):
    """Consume each membership row once; tools can be faked in source fixtures."""
    output.mkdir(mode=0o700)  # Never reuse or clear another run's artifacts.
    staging = output / "snapshots"
    staging.mkdir()
    counts = Counter()
    lint_counts = Counter()
    total = 0
    pending = []
    pending_bytes = 0
    batch_index = 0
    batch_files = 0
    batch_bytes = 0
    admitted = []
    rows_written = 0
    failures = False
    evidence = (output / "outcomes.jsonl").open("x", encoding="utf-8")
    def record(row):
        nonlocal rows_written, failures
        counts[row["outcome"]] += 1
        rows_written += 1
        failures |= row["outcome"] in {"input_error", "hash_mismatch", "oracle_error", "snapshot_changed"}
        evidence.write(json.dumps(row, ensure_ascii=False) + "\n")
        evidence.flush()

    def flush():
        nonlocal pending, pending_bytes, batch_index, batch_files, batch_bytes, failures
        if not pending:
            return
        directory = output / f"oracle-{pending[0][0]['id']:06d}"
        directory.mkdir()
        try:
            results, execution = tools.oracle([path for _, path in pending], directory)
        except (OSError, ValueError) as error:
            results, execution = {}, {"status": "oracle_error", "error": str(error)}
        (directory / "execution.json").write_text(json.dumps(execution, indent=2) + "\n")
        # One AST the dumper cannot JSON-encode (nesting deeper than json_encode's
        # 512 levels) empties the group's output: isolate the group's files so
        # only that file is withheld, and record it explicitly.
        unencodable = set()
        if not results and len(pending) > 1 and execution.get("status") == "oracle_output_error" \
                and execution.get("exit_code") == 0:
            for index, (_, path) in enumerate(pending):
                single = directory / f"single-{index:03d}"
                single.mkdir()
                try:
                    found, alone = tools.oracle([path], single)
                except (OSError, ValueError) as error:
                    found, alone = {}, {"status": "oracle_error", "error": str(error)}
                (single / "execution.json").write_text(json.dumps(alone, indent=2) + "\n")
                results.update(found)
                if not found and alone.get("status") == "oracle_output_error" and alone.get("exit_code") == 0:
                    unencodable.add(str(path))
        for row, snapshot in pending:
            try:
                oracle = results.get(str(snapshot))
                try:
                    row["lint"] = tools.lint(snapshot)
                except (OSError, ValueError) as error:
                    row["lint"] = {"status": "error", "error": str(error)}
                lint_status = row["lint"]["status"]
                lint_counts[lint_status] += 1
                failures |= lint_status not in {"accepted", "rejected_by_configured_php"}
                # Lint is cross-check evidence, NOT a veto or a syntax/version proof.
                if not oracle and str(snapshot) in unencodable:
                    # Not admitted and not a parser verdict: nikic produced no encodable AST.
                    row["outcome"] = "oracle_unencodable"
                elif not oracle:
                    row["outcome"] = "oracle_error"
                    row["oracle_execution"] = execution
                elif digest(read_bounded(snapshot, MAX_FILE)) != row["sha256"]:
                    row["outcome"] = "snapshot_changed"
                elif not oracle["ok"]:
                    row["outcome"] = "oracle_rejected"
                    row["oracle_error"] = oracle["error"]
                else:
                    if not batch_index or batch_files >= MAX_BATCH_FILES or batch_bytes + row["bytes"] > MAX_BATCH_BYTES:
                        batch_index += 1
                        batch_files = batch_bytes = 0
                        (output / f"admitted-{batch_index:04d}").mkdir()
                        admitted.append({"root": str(output / f"admitted-{batch_index:04d}"), "files": 0, "bytes": 0})
                    target = output / f"admitted-{batch_index:04d}" / snapshot.name
                    # Snapshot already contains exactly the independently parsed bytes.
                    with target.open("xb") as stream:
                        stream.write(read_bounded(snapshot, MAX_FILE))
                    row["outcome"] = "admitted"
                    row["admitted_path"] = str(target)
                    batch_files += 1
                    batch_bytes += row["bytes"]
                    admitted[-1].update(files=batch_files, bytes=batch_bytes)
            except (OSError, ValueError, KeyError, TypeError) as error:
                row.update(outcome="input_error", error=str(error))
            record(row)
        pending = []
        pending_bytes = 0

    try:
        for index, (manifest, original) in enumerate(inputs(manifests), 1):
            row = {"id": index, "manifest": str(manifest), "membership": original}
            try:
                source, size, expected, non_source = source_record(manifest, original, packagist_root)
                require(isinstance(size, int) and 0 <= size <= 16 * 1024 * 1024, "invalid/oversize recorded byte count")
                require(isinstance(expected, str) and HEX.fullmatch(expected), "missing input SHA-256")
                total += size
                require(total <= MAX_INPUT_BYTES, "total input byte budget exceeded")
                # Also hash non-UTF8/oversized/omitted input; never silently drop it.
                data = read_bounded(source, 16 * 1024 * 1024)
                row.update(source=str(source), bytes=len(data), sha256=digest(data))
                if len(data) != size or row["sha256"] != expected:
                    row["outcome"] = "hash_mismatch"
                elif non_source:
                    row["outcome"] = non_source
                elif len(data) > MAX_FILE:
                    row["outcome"] = "oversize"
                else:
                    try:
                        data.decode("utf-8")
                    except UnicodeDecodeError:
                        row["outcome"] = "non_utf8"
                    else:
                        require(source.suffix.lower() in EXTENSIONS, "unsupported PHP source extension")
                        snapshot = staging / f"{index:06d}{source.suffix.lower()}"
                        with snapshot.open("xb") as stream:
                            stream.write(data)
                        snapshot.chmod(0o400)
                        pending.append((row, snapshot))
                        pending_bytes += len(data)
                        if len(pending) >= 32 or pending_bytes >= 512 * 1024:
                            flush()
                        continue
                record(row)
            except (OSError, ValueError, KeyError, TypeError) as error:
                row.update(outcome="input_error", error=str(error))
                record(row)
        flush()
    except (OSError, ValueError, RecursionError) as error:
        failures = True
        (output / "incomplete.txt").write_text(str(error) + "\n")
        flush()  # Preserve earlier verified members even when a later row is malformed.
    finally:
        evidence.close()
        summary = {"format": "rustphp-php-admission-v1", "complete": not failures,
                   "oracle": tools.identity, "counts": dict(counts), "rows": rows_written,
                   "input_bytes": total, "batches": admitted, "lint_outcomes": dict(lint_counts),
                   "packagist_root": str(packagist_root) if packagist_root is not None else None,
                   "policy": "nikic acceptance admits exact UTF8 snapshots; PHP lint is an independent cross-check, never proof that newer-version source is invalid"}
        (output / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")
    return summary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--manifest", type=Path, action="append", required=True)
    parser.add_argument("--php", type=Path, required=True)
    parser.add_argument("--autoload", type=Path, required=True)
    parser.add_argument("--extension", action="append", default=[])
    parser.add_argument("--packagist-root", type=Path,
                        help="explicit common source base for nested Packagist batch manifests; default: manifest parent")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    require(len(args.manifest) <= 64, "at most 64 explicit manifests per run")
    require(hasattr(os, "sched_getaffinity"), "Linux CPU affinity required")
    os.sched_setaffinity(0, sorted(os.sched_getaffinity(0))[:2])
    if os.getpriority(os.PRIO_PROCESS, 0) < 10:
        os.nice(10 - os.getpriority(os.PRIO_PROCESS, 0))
    output = args.output.absolute()
    require(output.parent.is_dir() and not output.exists(), "output must be fresh under an existing temporary parent")
    require(not any(p.is_symlink() for p in output.parents), "output parent must not traverse symlinks")
    # Admitted corpora may also persist with the reinstallable RustPHP tools
    # (they survive the /tmp wipe on reboot).
    persistent = Path.home() / ".local/share/rustphp-tools/corpora"
    require(any(p.parent == Path('/tmp') and p.name in ('rustpy-work', 'rustphp-work') for p in output.parents)
            or persistent in output.parents,
            "output must be nested under an existing RustPHP temporary root or ~/.local/share/rustphp-tools/corpora")
    manifests = [p.absolute() for p in args.manifest]
    tools = Tools(args.php.absolute(), args.autoload.absolute(), args.extension, output.parent)
    summary = admit(manifests, output, tools, args.packagist_root.absolute() if args.packagist_root else None)
    print(json.dumps(summary, indent=2))
    return 0 if summary["complete"] and summary["batches"] else 1


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (OSError, ValueError, KeyError) as error:
        raise SystemExit("PHP corpus admission refused: " + str(error))
