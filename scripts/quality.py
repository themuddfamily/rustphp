#!/usr/bin/env python3
"""Print native PHP final gates by default; execute one explicit capped gate.
No dependency installation, downloads, GUI startup or publication is implicit.
Inherited Python harnesses and interpreter oracles require explicit --python.
"""
import argparse
import os
from pathlib import Path
import shlex
import sys
import tempfile
import shutil

ROOT = Path(__file__).resolve().parent.parent
STAGES = {
    "fmt": ["cargo", "fmt", "--all", "--", "--check"],
    "clippy": ["cargo", "clippy", "--locked", "--workspace", "--all-targets", "--", "-D", "warnings"],
    "unit": ["cargo", "test", "--locked", "--workspace", "--no-fail-fast", "--", "--test-threads=2"],
    "docs": ["cargo", "test", "--locked", "--workspace", "--doc", "--", "--test-threads=2"],
    "build": ["cargo", "build", "--locked", "-p", "rustphp", "--bin", "rustphp"],
    "qa": ["cargo", "test", "--locked", "--manifest-path", "qa/Cargo.toml", "--no-fail-fast", "--", "--test-threads=2"],
    "oracle-valid": ["cargo", "test", "--locked", "-p", "rustphp-syntax", "--test", "corpus", "corpus_stdlib_parses_without_errors", "--", "--ignored", "--test-threads=1"],
    "oracle-mutation": ["cargo", "test", "--locked", "-p", "rustphp-syntax", "--test", "corpus", "corpus_mutated_sources_never_panic", "--", "--ignored", "--test-threads=1"],
    "corpus": ["cargo", "test", "--locked", "--manifest-path", "qa/Cargo.toml", "--test", "parser_sources", "--", "--ignored", "--test-threads=1"],
    "deny": ["cargo", "deny", "--frozen", "--config", "qa/deny.toml", "check"],
    "bench": ["cargo", "bench", "--locked", "--manifest-path", "qa/Cargo.toml", "--bench", "editor_pipeline"],
    "fuzz": ["cargo", "+nightly", "fuzz", "run", "--fuzz-dir", "qa/fuzz", "php", "--", "-max_total_time=60", "-max_len=65536", "-rss_limit_mb=2048", "-jobs=1", "-workers=1"],
}
PHP_EXTENSIONS = (".php", ".phtml", ".inc")
PYTHON_EXTENSIONS = (".py", ".pyi")
# Shared contract with qa/tests/parser_sources.rs; count every discovered entry.
MAX_CORPUS_ENTRIES = 50_000
MAX_CORPUS_DEPTH = 32


def stage_command(stage, python=False):
    """Pure command plan; Python is never selected by inherited environment."""
    if stage.startswith("oracle-") and not python:
        raise ValueError("Python oracle gates require explicit --python")
    if python and stage not in ("qa", "corpus", "bench", "fuzz", "oracle-valid", "oracle-mutation"):
        raise ValueError("--python applies to qa, corpus, bench, fuzz and oracle gates")
    command = list(STAGES[stage])
    if python:
        if stage == "corpus":
            command[command.index("parser_sources")] = "python_parser_sources"
        elif stage == "fuzz":
            command[command.index("qa/fuzz") + 1] = "python"
        at = command.index("--") if "--" in command else len(command)
        command[at:at] = ["--features", "python"]
    return command


def allocated_temporary(value):
    path = Path(value).resolve()
    # Only an existing nested directory under one already allocated RustPHP root
    # qualifies. /tmp itself, a top-level root and the user's profile fail closed.
    if not path.is_dir() or not any(
        parent.parent == Path("/tmp")
        and ("rustphp" in parent.name.lower() or parent.name == "rustpy-work")
        for parent in path.parents
    ):
        raise ValueError("TMPDIR must already exist inside an existing top-level RustPHP temporary root, not /tmp or a user profile")
    return path


def _corpus_files(root, remaining):
    # Stream directory entries: os.walk would allocate an unbounded file/name
    # list before yielding one directory, defeating the discovery budget.
    stack = [(root, 0)]
    while stack:
        directory, depth = stack.pop()
        if depth > MAX_CORPUS_DEPTH:
            raise ValueError("corpus directory depth exceeds 32")
        try:
            with os.scandir(directory) as entries:
                for entry in entries:
                    if remaining[0] == 0:
                        raise ValueError("declared corpus exceeds 50000 directory entries; split into explicit batches")
                    remaining[0] -= 1
                    if entry.is_symlink():
                        continue
                    path = Path(entry.path)
                    if entry.is_dir(follow_symlinks=False):
                        stack.append((path, depth + 1))
                    elif entry.is_file(follow_symlinks=False):
                        yield path
        except OSError as error:
            raise ValueError(f"cannot inspect declared corpus directory {directory}: {error}") from error


def admitted_corpus(value, extensions=PHP_EXTENSIONS):
    if not value:
        raise ValueError("explicit nonempty corpus roots required")
    roots = value.split(os.pathsep)
    remaining = [MAX_CORPUS_ENTRIES]
    for raw in roots:
        if not raw:
            raise ValueError("empty corpus path component is not a declared root")
        root = Path(raw)
        if not root.is_dir() or root.is_symlink():
            raise ValueError(f"corpus root must be an existing non-symlink directory: {root}")
        found = False
        for path in _corpus_files(root, remaining):
            if path.suffix in extensions and not path.is_symlink() and path.is_file():
                found = True
            # Finish the bounded discovery even after finding source, so a
            # broad non-PHP tree cannot bypass admission with one early file.
        if not found:
            raise ValueError(f"declared corpus root has no regular {', '.join(extensions)} inputs: {root}")
    return roots


def gate_environment(environment, gate_directory):
    env = environment.copy()
    for key in ("CARGO_BUILD_JOBS", "RAYON_NUM_THREADS", "RUST_TEST_THREADS"):
        env[key] = "2"
    env["CARGO_NET_OFFLINE"] = "true"
    env["RUSTUP_AUTO_INSTALL"] = "0"
    env.pop("RUSTPHP_TRUST_ALL",None)
    env["CARGO_TARGET_DIR"] = str(Path(env["CARGO_TARGET_DIR"]).resolve())
    for key, name in (("RUSTPHP_CONFIG_DIR","config"),("RUSTPHP_SYSTEM_DIR","system"),("RUSTPHP_LOG_DIR","logs"),("XDG_CONFIG_HOME","xdg-config"),("XDG_CACHE_HOME","xdg-cache"),("XDG_DATA_HOME","xdg-data"),("XDG_STATE_HOME","xdg-state")):
        directory = gate_directory/name
        directory.mkdir()
        env[key] = str(directory)
    env["TMPDIR"] = str(gate_directory)
    return env


def fuzz_arguments(command, gate_directory, python=False):
    corpus = gate_directory/"fuzz-corpus"
    corpus.mkdir()
    artifacts = gate_directory/"fuzz-artifacts"
    artifacts.mkdir()
    # libFuzzer writes only its first corpus; tracked seeds are a secondary
    # read-only input. Never grow or minimize the repository seed directory.
    command = list(command)
    at = command.index("--") + 1
    seeds = "python" if python else "php"
    command[at:at] = [str(corpus), str(ROOT/"qa/fuzz/corpus"/seeds)]
    command.append("-artifact_prefix=" + str(artifacts) + os.sep)
    return command


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("stage", choices=STAGES)
    parser.add_argument("--python", action="store_true", help="opt in to inherited Python QA, corpus, fuzz, benchmark or interpreter-oracle harnesses")
    parser.add_argument("--execute", action="store_true", help="execute the selected final gate; otherwise print only")
    args = parser.parse_args()
    try:
        command = stage_command(args.stage, args.python)
    except ValueError as error:
        parser.error(str(error))
    print(shlex.join(command), flush=True)
    if not args.execute:
        return 0
    if not hasattr(os, "sched_getaffinity") or not hasattr(os, "sched_setaffinity"):
        parser.error("execution wrapper requires Linux affinity; use documented native-platform resource controls")
    target = os.environ.get("CARGO_TARGET_DIR")
    temporary = os.environ.get("TMPDIR")
    if not target or not temporary:
        parser.error("set existing shared CARGO_TARGET_DIR and isolated TMPDIR inside the existing RustPHP temporary root")
    if not Path(target).is_dir():
        parser.error("shared target directory must already exist")
    try:
        temporary = allocated_temporary(temporary)
        if args.stage == "corpus":
            variable = "RUSTPHP_PYTHON_VALID_CORPUS_DIRS" if args.python else "RUSTPHP_VALID_CORPUS_DIRS"
            admitted_corpus(os.environ.get(variable), PYTHON_EXTENSIONS if args.python else PHP_EXTENSIONS)
        if args.stage.startswith("oracle-"):
            admitted_corpus(os.environ.get("RUSTPHP_CORPUS_DIRS"), (".py",))
            python = os.environ.get("RUSTPHP_CORPUS_PYTHON")
            if not python or shutil.which(python) is None:
                raise ValueError("set RUSTPHP_CORPUS_PYTHON to an existing explicitly provisioned interpreter")
        if args.stage == "fuzz":
            seeds = "python" if args.python else "php"
            admitted_corpus(str(ROOT/"qa/fuzz/corpus"/seeds), PYTHON_EXTENSIONS if args.python else PHP_EXTENSIONS)
    except ValueError as error:
        parser.error(str(error))
    cpus = sorted(os.sched_getaffinity(0))[:2]
    os.sched_setaffinity(0, cpus)
    if os.getpriority(os.PRIO_PROCESS,0) < 10:
        os.nice(10-os.getpriority(os.PRIO_PROCESS,0))
    # Preserve failed gate evidence; all new outputs stay under the admitted
    # existing root, while Cargo continues using the one shared target/cache.
    gate_directory = Path(tempfile.mkdtemp(prefix="quality-" + args.stage + "-",dir=temporary))
    environment = gate_environment(os.environ,gate_directory)
    if args.stage == "fuzz":
        command = fuzz_arguments(command,gate_directory,args.python)
    print("isolated outputs: " + str(gate_directory),flush=True)
    print(shlex.join(command),flush=True)
    os.chdir(ROOT)
    os.execvpe(command[0], command, environment)


if __name__ == "__main__":
    sys.exit(main())
