#!/usr/bin/env python3
"""Print final gates by default; execute one explicit gate with Linux CPU caps.
No dependency installation, downloads, GUI startup or publication is implicit.
"""
import argparse
import os
from pathlib import Path
import shlex
import sys

ROOT = Path(__file__).resolve().parent.parent
STAGES = {
    "fmt": ["cargo", "fmt", "--all", "--", "--check"],
    "clippy": ["cargo", "clippy", "--locked", "--workspace", "--all-targets", "--", "-D", "warnings"],
    "unit": ["cargo", "test", "--locked", "--workspace", "--no-fail-fast", "--", "--test-threads=2"],
    "docs": ["cargo", "test", "--locked", "--workspace", "--doc", "--", "--test-threads=2"],
    "build": ["cargo", "build", "--locked", "-p", "rustpy", "--bin", "rustpy"],
    "qa": ["cargo", "test", "--manifest-path", "qa/Cargo.toml", "--", "--test-threads=2"],
    "oracle-valid": ["cargo", "test", "--locked", "-p", "rustpy-syntax", "--test", "corpus", "corpus_stdlib_parses_without_errors", "--", "--ignored", "--test-threads=1"],
    "oracle-mutation": ["cargo", "test", "--locked", "-p", "rustpy-syntax", "--test", "corpus", "corpus_mutated_sources_never_panic", "--", "--ignored", "--test-threads=1"],
    "corpus": ["cargo", "test", "--manifest-path", "qa/Cargo.toml", "--test", "parser_sources", "--", "--ignored", "--test-threads=1"],
    "deny": ["cargo", "deny", "--config", "qa/deny.toml", "check"],
    "bench": ["cargo", "bench", "--manifest-path", "qa/Cargo.toml", "--bench", "editor_pipeline"],
    "fuzz": ["cargo", "+nightly", "fuzz", "run", "--fuzz-dir", "qa/fuzz", "python", "--", "-max_total_time=60", "-max_len=65536", "-rss_limit_mb=2048", "-jobs=1", "-workers=1"],
}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("stage", choices=STAGES)
    parser.add_argument("--execute", action="store_true", help="execute the selected final gate; otherwise print only")
    args = parser.parse_args()
    command = list(STAGES[args.stage])
    print(shlex.join(command), flush=True)
    if not args.execute:
        return 0
    if not hasattr(os, "sched_getaffinity") or not hasattr(os, "sched_setaffinity"):
        parser.error("execution wrapper requires Linux affinity; use documented native-platform resource controls")
    target = os.environ.get("CARGO_TARGET_DIR")
    temporary = os.environ.get("TMPDIR")
    if not target or not temporary:
        parser.error("set existing shared CARGO_TARGET_DIR and isolated TMPDIR inside the existing RustPy temporary root")
    if not Path(target).is_dir() or not Path(temporary).is_dir():
        parser.error("target and temporary directories must already exist; this wrapper creates neither")
    if args.stage == "corpus" and not os.environ.get("RUSTPY_VALID_CORPUS_DIRS"):
        parser.error("set RUSTPY_VALID_CORPUS_DIRS to explicitly provisioned valid-source .py/.pyi roots")
    if args.stage == "fuzz":
        command.append("-artifact_prefix=" + str(Path(temporary).resolve()) + os.sep)
    cpus = sorted(os.sched_getaffinity(0))[:2]
    os.sched_setaffinity(0, cpus)
    os.nice(10)
    for key in ("CARGO_BUILD_JOBS", "RAYON_NUM_THREADS", "RUST_TEST_THREADS"):
        os.environ[key] = "2"
    os.chdir(ROOT)
    os.execvp(command[0], command)


if __name__ == "__main__":
    sys.exit(main())
