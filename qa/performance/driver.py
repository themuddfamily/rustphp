#!/usr/bin/env python3
"""Final acceptance driver. Default prints a plan; only --execute starts work.

Examples (FINAL GATE ONLY, not feature implementation):
  python3 qa/performance/driver.py native10k --binary ./target/debug/rustpy --output "$TMPDIR/perf-10k" --execute
  python3 qa/performance/driver.py memory100k --binary ./target/debug/rustpy --output "$TMPDIR/perf-100k" --seconds 110 --execute
  python3 qa/performance/driver.py largefile --binary ./target/debug/rustpy --output "$TMPDIR/perf-large" --execute
  python3 qa/performance/driver.py million --output "$TMPDIR/perf-million" --seconds 300 --execute
Native GUI execution is ONLY through unchanged scripts/smoke.sh and its private
Xvfb; inherited real DISPLAY is removed. Its fixed debug binary and forced
software renderer are authoritative. Hardware acceptance is unavailable here.
Native limits are60..110s beneath smoke.sh's120s timeout; 300s native requests
are unavailable, not truncated. Million is a separate nonGUI30..300s stage.
Fresh generated-project-only trust/config/system directories are isolated.
Evidence/failures are retained; no build or installation is implicit in native
stages. Million explicitly invokes the existing release test.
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
SMOKE = ROOT / "scripts/smoke.sh"
SMOKE_BINARY = ROOT / "target/debug/rustpy"


def native_contract(seconds, renderer):
    if renderer != "software":
        raise ValueError("unavailable: unchanged scripts/smoke.sh forces software GL; hardware measurement needs a separately authorized native path")
    if not 60 <= seconds <= 110:
        raise ValueError("unavailable: native smoke runs require60..110s under unchanged smoke.sh120s timeout;300s native requests are unsupported")
    return seconds-20


def measured_binary(requested, actual=SMOKE_BINARY):
    if requested is None or not requested.is_file() or not actual.is_file():
        raise ValueError("explicit existing --binary and ./target/debug/rustpy used by smoke.sh are required; build centrally first")
    actual_sha = hashlib.sha256(actual.read_bytes()).hexdigest()
    if hashlib.sha256(requested.read_bytes()).hexdigest() != actual_sha:
        raise ValueError("--binary SHA does not match ./target/debug/rustpy actually launched by unchanged smoke.sh")
    return actual.resolve(), actual_sha


def smoke_environment(environment, delay):
    env = environment.copy()
    env["RUSTPY_SMOKE_DELAY"] = str(delay)
    env["RUSTPY_SMOKE_UNTRUSTED"] = "1"
    for key in ("RUSTPY_TRUST_ALL","DISPLAY","WAYLAND_DISPLAY"):
        env.pop(key,None)
    return env


def smoke_command(project, active, script, output):
    return [str(SMOKE),"--new-window",str(project),"--open-file",str(active),"--input-script",str(script),"--screenshot",str(output/"final.png")]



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


def proc_snapshot():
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
    return parents, resident


def descendants(root_pid, parents):
    owned = {root_pid}
    while True:
        expanded = owned | {pid for pid,parent in parents.items() if parent in owned}
        if expanded == owned: return owned
        owned = expanded


def process_tree_rss(root_pid, parents, resident):
    return sum(resident.get(pid,0) for pid in descendants(root_pid,parents))


def trace_pid(trace):
    try:
        with trace.open() as source:
            first = source.readline(65536)
        row = json.loads(first)
        pid = row.get("pid")
        return pid if row.get("schema") == 1 and type(pid) is int and pid > 0 else None
    except (OSError,ValueError):
        return None


def identify_app(pid, wrapper_pid, parents, expected_sha):
    if pid not in descendants(wrapper_pid,parents) or pid == wrapper_pid:
        raise ValueError("trace PID is not a RustPy descendant of the owned smoke wrapper")
    executable = Path(f"/proc/{pid}/exe")
    if hashlib.sha256(executable.read_bytes()).hexdigest() != expected_sha:
        raise ValueError("trace process executable SHA does not match the measured smoke binary")
    # Linux process birth, rounded down to its kernel clock tick. This keeps
    # cold RustPy launch distinct from Xvfb/wrapper startup (also retained).
    fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")",1)[1].split()
    born_ticks = int(fields[19])
    clock_hz = os.sysconf("SC_CLK_TCK")
    epoch_ns = time.time_ns() - int((time.clock_gettime(time.CLOCK_BOOTTIME)-born_ticks/clock_hz)*1e9)
    return dict(app_pid=pid, app_pid_verified=True, app_start_epoch_ns=epoch_ns,
                app_start_precision_ms=1000/clock_hz, app_executable_sha256=expected_sha)


def terminate(process):
    if process.poll() is not None: return
    os.killpg(process.pid,signal.SIGTERM)
    try: process.wait(timeout=5)
    except subprocess.TimeoutExpired:
        os.killpg(process.pid,signal.SIGKILL)
        process.wait(timeout=5)


def run(args):
    output = args.output.resolve()
    if args.stage != "million":
        delay = native_contract(args.seconds,args.renderer)
        binary, binary_sha = measured_binary(args.binary)
    env, cpus = controls(output)
    metadata = dict(schema=1, stage=args.stage, renderer=args.renderer, cpus=cpus, nice=os.getpriority(os.PRIO_PROCESS,0), caps={k:env[k] for k in ("CARGO_BUILD_JOBS","RAYON_NUM_THREADS","RUST_TEST_THREADS")}, peak_tree_rss_bytes=0, peak_app_rss_bytes=0, peak_app_tree_rss_bytes=0, app_pid=None, app_pid_verified=False, timed_out=False)
    if args.stage == "million":
        command = ["cargo","test","--locked","--release","-p","rustpy-analysis","--test","million_line_project","million_line_parallel_project_analysis_retains_all_diagnostics_with_a_small_disk_cache","--","--ignored","--exact","--nocapture","--test-threads=2"]
    else:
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
        env = smoke_environment(env,delay)
        command = smoke_command(project,active,script,output)
        metadata.update(binary_sha256=binary_sha, binary_path=str(binary),
                        smoke_script_sha256=hashlib.sha256(SMOKE.read_bytes()).hexdigest(),
                        gui_route="scripts/smoke.sh", native_timeout_seconds=args.seconds,
                        screenshot_delay_seconds=delay, screenshot_deadline_seconds=max(20,delay+15),
                        hardware_measurement="unavailable: smoke.sh forces software renderer")
    metadata["command"] = command
    metadata["start_epoch_ns"] = time.time_ns()
    with (output/"stdout.log").open("wb") as stdout, (output/"stderr.log").open("wb") as stderr:
        process = subprocess.Popen(command,cwd=ROOT,env=env,stdout=stdout,stderr=stderr,start_new_session=True)
        metadata["wrapper_pid"] = process.pid
        started = time.monotonic()
        sentinel_written = False
        try:
            while process.poll() is None:
                elapsed = time.monotonic()-started
                parents, resident = proc_snapshot()
                metadata["peak_tree_rss_bytes"] = max(metadata["peak_tree_rss_bytes"],process_tree_rss(process.pid,parents,resident))
                if args.stage != "million":
                    if not metadata["app_pid_verified"]:
                        pid = trace_pid(output/"trace.jsonl")
                        if pid is not None:
                            try:
                                metadata.update(identify_app(pid,process.pid,parents,binary_sha))
                            except (OSError,ValueError) as error:
                                metadata["app_identity_error"] = str(error)
                                terminate(process)
                                break
                    if metadata["app_pid_verified"]:
                        app_pid = metadata["app_pid"]
                        metadata["peak_app_rss_bytes"] = max(metadata["peak_app_rss_bytes"],resident.get(app_pid,0))
                        metadata["peak_app_tree_rss_bytes"] = max(metadata["peak_app_tree_rss_bytes"],process_tree_rss(app_pid,parents,resident))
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
    parser.add_argument("--renderer",choices=("gpu","software"),default="software")
    parser.add_argument("--seconds",type=int,default=90)
    parser.add_argument("--execute",action="store_true")
    args = parser.parse_args()
    if args.stage == "million":
        if not 30 <= args.seconds <= 300: parser.error("million timeout must be30..300 seconds")
    else:
        try: native_contract(args.seconds,args.renderer)
        except ValueError as error: parser.error(str(error))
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
# cold-start evidence, then memory100k and largefile, all through smoke.sh.
# Hardware/native platforms remain unavailable through this software-only path;
# no whole-roadmap acceptance is inferred from these stages.
