#!/usr/bin/env python3
"""Final acceptance driver. Default prints a plan; only --execute starts work.

Examples (FINAL GATE ONLY, not feature implementation):
  python3 qa/performance/driver.py native10k --binary "$CARGO_TARGET_DIR/release/rustpy" --output "$TMPDIR/perf-10k" --execute
  python3 qa/performance/driver.py memory100k --binary "$CARGO_TARGET_DIR/release/rustpy" --output "$TMPDIR/perf-100k" --seconds 300 --execute
  python3 qa/performance/driver.py largefile --binary "$CARGO_TARGET_DIR/release/rustpy" --output "$TMPDIR/perf-large" --renderer software --execute
  python3 qa/performance/driver.py million --output "$TMPDIR/perf-million" --execute
Native DISPLAY must be explicitly provisioned (e.g. existing Xvfb). A fresh
process/config/system directory is used per run; OS page caches are not dropped.
Evidence and failures are retained. No network, installations or builds implicit
in native stages. The million stage explicitly invokes the existing release test.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import signal
import re
import subprocess
import sys
import time
from acceptance import evaluate

ROOT = Path(__file__).resolve().parents[2]


def controls(output):
    if sys.platform != "linux" or not hasattr(os, "sched_setaffinity"):
        raise ValueError("unavailable: Linux affinity + /proc driver; native Windows/macOS evidence must use native resource/job/RSS controls")
    target = Path(os.environ.get("CARGO_TARGET_DIR", ""))
    temporary = Path(os.environ.get("TMPDIR", ""))
    if not os.environ.get("CARGO_TARGET_DIR") or not target.is_dir():
        raise ValueError("set existing shared CARGO_TARGET_DIR; no alternate build cache")
    if not os.environ.get("TMPDIR") or not temporary.is_dir() or temporary.resolve().parent == Path("/tmp"):
        raise ValueError("set an existing isolated TMPDIR nested inside an existing RustPy temporary root")
    if not output.resolve().is_relative_to(temporary.resolve()) or output.resolve() == temporary.resolve():
        raise ValueError("output must be a child of the isolated TMPDIR")
    if not output.is_dir() or any(output.iterdir()):
        raise ValueError("explicitly create an empty output directory first; prior evidence is never overwritten")
    cpus = sorted(os.sched_getaffinity(0))[:2]
    if not cpus:
        raise ValueError("empty allowed affinity")
    os.sched_setaffinity(0, cpus)
    # Ensure niceness >=10; do not cumulatively penalize an already capped shell.
    if os.getpriority(os.PRIO_PROCESS,0) < 10:
        os.nice(10-os.getpriority(os.PRIO_PROCESS,0))
    env = os.environ.copy()
    env.update(CARGO_BUILD_JOBS="2", RAYON_NUM_THREADS="2", RUST_TEST_THREADS="2")
    return env, cpus


def prepare(output, stage):
    """Bounded workload creation is an explicit part of --execute only."""
    project = output / "project"
    project.mkdir()
    count = {"native10k":10_000,"memory100k":100_000,"largefile":1}[stage]
    digest = hashlib.sha256()
    for number in range(count):
        directory = project / f"package_{number//100:04}"
        directory.mkdir(exist_ok=True)
        source = f"def compute_{number}(value: int) -> int:\n    return value + {number}\n"
        (directory/f"module_{number:06}.py").write_text(source)
        digest.update(source.encode())
    active = project / "active.py"
    if stage == "largefile":
        text = "value = 1234567890123456789012345678901234567890\n" * 120_000
    else:
        # Real 5k-line document; no million-line single-file surrogate.
        text = "".join(f"value_{i:04} = {i}\n" for i in range(5000)) + "result = value"
    active.write_text(text)
    script = output / "input.txt"
    commands = ["wait 3", "key End ctrl"]
    if stage != "largefile":
        for _ in range(25):
            commands += ["key Space ctrl", "wait 0.15", "key Escape", "type x", "key Backspace", "wait 0.35"]
        for action in ("Power Save Mode", "Power Save Mode", "Invalidate Caches"):
            commands += ["key A ctrl shift", "wait 0.2", "typefast " + action, "wait 0.2", "key Enter", "wait 0.5"]
            if action == "Power Save Mode": commands += ["type x", "key Backspace", "wait 1"]
    else:
        commands += ["key Home ctrl", "key End ctrl", "wait 1", "key Home ctrl"]
    # Save only our generated active document so coordinated native quit does
    # not stop at an unsaved-edits prompt after the reversible typing samples.
    commands += ["key S ctrl", "wait 0.5"]
    script.write_text("\n".join(commands)+"\n")
    inventory = dict(project_files=count+1, active_lines=len(text.splitlines()), active_bytes=len(text.encode()), generated_content_sha256=digest.hexdigest())
    (output/"inventory.json").write_text(json.dumps(inventory,indent=2))
    return project, active, script, inventory


def process_tree_rss(root_pid):
    """Aggregate the application's observed live descendants at this sample."""
    parents, resident = {}, {}
    for entry in Path("/proc").iterdir():
        if not entry.name.isdigit(): continue
        try:
            status = (entry/"status").read_text()
            fields = dict(line.split(":",1) for line in status.splitlines() if ":" in line)
            parents[int(entry.name)] = int(fields["PPid"].strip())
            resident[int(entry.name)] = int(fields.get("VmRSS","0 kB").split()[0])*1024
        except (FileNotFoundError, PermissionError, ProcessLookupError, ValueError, KeyError):
            continue
    owned = {root_pid}
    while True:
        expanded = owned | {pid for pid,parent in parents.items() if parent in owned}
        if expanded == owned: break
        owned = expanded
    return sum(resident.get(pid,0) for pid in owned)


def terminate(process):
    if process.poll() is not None: return
    os.killpg(process.pid,signal.SIGTERM)
    try: process.wait(timeout=5)
    except subprocess.TimeoutExpired:
        os.killpg(process.pid,signal.SIGKILL)
        process.wait(timeout=5)


def run(args):
    output = args.output.resolve()
    env, cpus = controls(output)
    metadata = dict(schema=1, stage=args.stage, renderer=args.renderer, cpus=cpus, nice=os.getpriority(os.PRIO_PROCESS,0), caps={k:env[k] for k in ("CARGO_BUILD_JOBS","RAYON_NUM_THREADS","RUST_TEST_THREADS")}, peak_tree_rss_bytes=0, timed_out=False)
    if args.stage == "million":
        command = ["cargo","test","--locked","--release","-p","rustpy-analysis","--test","million_line_project","million_line_parallel_project_analysis_retains_all_diagnostics_with_a_small_disk_cache","--","--ignored","--exact","--nocapture","--test-threads=2"]
    else:
        if not args.binary or not args.binary.is_file(): raise ValueError("explicit existing native binary required; build centrally first")
        if not env.get("DISPLAY"): raise ValueError("unavailable: provision an isolated native DISPLAY/Xvfb before this gate")
        project, active, script, inventory = prepare(output,args.stage)
        metadata["inventory"] = inventory
        for key, directory in (("RUSTPY_CONFIG_DIR","config"),("RUSTPY_SYSTEM_DIR","system"),("RUSTPY_LOG_DIR","logs")):
            (output/directory).mkdir()
            env[key] = str(output/directory)
        # Trust only the generated canonical fixture, using the IDE-owned
        # settings authority. No user project or containing location is trusted.
        settings = {"trusted_projects":[str(project.resolve())],
                    "updates":{"check_automatically":False,"download_automatically":False},
                    "diagnostics":{"collect_usage_statistics":False}}
        (output/"config"/"settings.json").write_text(json.dumps(settings,indent=2))
        env["RUSTPY_PERFORMANCE_TRACE"] = str(output/"trace.jsonl")
        env["RUSTPY_SMOKE_DELAY"] = str(args.seconds-5)
        if args.renderer == "software": env["LIBGL_ALWAYS_SOFTWARE"] = "1"
        else: env.pop("LIBGL_ALWAYS_SOFTWARE",None)
        command = [str(args.binary.resolve()),"--new-window",str(project),"--open-file",str(active),"--input-script",str(script),"--screenshot",str(output/"final.png")]
        metadata["binary_sha256"] = hashlib.sha256(args.binary.read_bytes()).hexdigest()
    metadata["command"] = command
    metadata["start_epoch_ns"] = time.time_ns()
    with (output/"stdout.log").open("wb") as stdout, (output/"stderr.log").open("wb") as stderr:
        process = subprocess.Popen(command,cwd=ROOT,env=env,stdout=stdout,stderr=stderr,start_new_session=True)
        metadata["app_pid"] = process.pid
        started = time.monotonic()
        sentinel_written = False
        try:
            while process.poll() is None:
                elapsed = time.monotonic()-started
                metadata["peak_tree_rss_bytes"] = max(metadata["peak_tree_rss_bytes"],process_tree_rss(process.pid))
                if metadata["peak_tree_rss_bytes"] >= 1_000_000_000:
                    # Cooperative shared-PC watchdog: preserve failure rather
                    # than continuing an already failed memory/resource gate.
                    metadata["memory_limit_exceeded"] = True
                    terminate(process)
                    break
                if args.stage != "million" and elapsed > 8 and not sentinel_written:
                    sentinel = project/"external-watcher-sentinel.py"
                    metadata["watcher_path"] = str(sentinel)
                    metadata["watcher_write_epoch_ns"] = time.time_ns()
                    sentinel.write_text("external_change = True\n")
                    sentinel_written = True
                if elapsed > args.seconds:
                    metadata["timed_out"] = True
                    terminate(process)
                    break
                time.sleep(.05)
        finally:
            terminate(process)
        metadata["returncode"] = process.returncode
        metadata["elapsed_seconds"] = time.monotonic()-started
    (output/"run.json").write_text(json.dumps(metadata,indent=2))
    if args.stage == "million":
        # The real Rust workload asserts >=1M lines, diagnostic completeness,
        # cache limits and stable IDs. Preserve raw output; no substitute test.
        raw = (output/"stdout.log").read_text(errors="replace") + (output/"stderr.log").read_text(errors="replace")
        measured = re.search(r"(\d+) lines \((\d+) nonblank Python lines\) / 128 files", raw)
        complete = measured is not None and int(measured[1]) >= 1_000_000 and int(measured[2]) >= 900_000 and "1 passed; 0 failed" in raw
        result = dict(status="pass" if complete and process.returncode == 0 and not metadata["timed_out"] and not metadata.get("memory_limit_exceeded") else "fail", observed_lines=int(measured[1]) if measured else None, boundary="existing million-line test; native latency/memory require separate stages")
    else:
        trace = output/"trace.jsonl"
        try: rows = [json.loads(line) for line in trace.read_text().splitlines()]
        except (OSError,ValueError) as error: rows = []; metadata["trace_error"] = str(error)
        result = evaluate(rows,metadata)
    (output/"run.json").write_text(json.dumps(metadata,indent=2))
    (output/"acceptance.json").write_text(json.dumps(result,indent=2))
    print(json.dumps(result,indent=2))
    return 0 if result["status"] == "pass" else 1


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("stage",choices=("native10k","memory100k","largefile","million"))
    parser.add_argument("--binary",type=Path)
    parser.add_argument("--output",type=Path,required=True)
    parser.add_argument("--renderer",choices=("gpu","software"),default="gpu")
    parser.add_argument("--seconds",type=int,default=90)
    parser.add_argument("--execute",action="store_true")
    args = parser.parse_args()
    if not 30 <= args.seconds <= 300: parser.error("bounded timeout must be30..300 seconds")
    if not args.execute:
        print(json.dumps(dict(stage=args.stage, output=str(args.output), renderer=args.renderer, execution="deferred; add --execute only during final verification", limits="two cores, nice>=10, Cargo2/Rayon2/test2, existing shared target and nested TMPDIR", evidence=["run.json","inventory.json (native)","trace.jsonl (native)","acceptance.json","stdout.log","stderr.log","final.png (native)"]),indent=2))
        return 0
    try: return run(args)
    except (OSError,ValueError) as error:
        print(f"unavailable/error (not passed): {error}",file=sys.stderr)
        return 2

if __name__ == "__main__":
    sys.exit(main())

# Final additional source-contract commands (same inherited resource controls):
# python3 -m unittest discover -s qa/performance -p 'test_*.py'
# cargo test --locked --release -p rustpy-ui -p rustpy-index -p rustpy-analysis --lib -- --test-threads=2
# Run the native10k driver five times into distinct empty nested output dirs for
# cold-start evidence, then memory100k and largefile. All four renderer/stage
# combinations in requirements.json are required; any unavailable GPU/native
# platform remains unavailable, not a passing software-only substitute.
