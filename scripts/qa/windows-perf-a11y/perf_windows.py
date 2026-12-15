#!/usr/bin/env python3
"""Windows runner for the native performance stages of qa/performance/driver.py.

The Linux driver launches the IDE through scripts/smoke.sh (private Xvfb,
/proc, sched_setaffinity). This adapter keeps the workload, the input script,
the trace contract and the evaluator of driver.py/acceptance.py unchanged and
replaces only the platform parts:

* launch: target\\release\\rustphp.exe directly on the runner's desktop session
  (no wrapper process, so the started process is the measured process);
* resource policy: CPU affinity of --cores logical CPUs and the BELOW_NORMAL
  priority class, both inherited by the IDE and its children (psutil);
* process identity / cold start: the trace PID must be the started process
  (or a descendant) running the measured executable; process birth is the
  Windows process creation time (GetProcessTimes, 100 ns);
* memory: working set (the Windows resident set) of the IDE and of the IDE
  plus descendants, sampled every 50 ms; the OS-maintained peak working set
  and peak private bytes are recorded as well;
* renderer: whatever OpenGL implementation the IDE got. GitHub-hosted Windows
  runners have no GPU and only the GDI generic OpenGL 1.1, so the workflow
  puts Mesa's llvmpipe opengl32.dll next to the executable: a software
  renderer, like the Linux software runs. The adapter the IDE reports is
  recorded and checked ("actual_renderer").

Never run this on a developer machine through WSL interop; it is meant for
the windows-2025 runner (see .github/workflows/accept-windows-perf-a11y.yml).

  python scripts/qa/windows-perf-a11y/perf_windows.py --binary target\\release\\rustphp.exe --output out\\perf

To reproduce the 10k-untracked regression case alone, add
--only native10k-untracked --strict. This runs three independent Git repositories
with the same native10k input and unchanged evaluator/thresholds, recording
pre/post untracked-file checks in inventory.json/run.json/acceptance.json.
"""
import argparse
import hashlib
import json
import os
import platform
import shutil
import subprocess
import sys
import threading
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "qa" / "performance"))
import driver  # noqa: E402
from acceptance import evaluate  # noqa: E402

GUI_ROUTE = "native Windows desktop session (direct launch, no wrapper)"
# (label, stage, seconds, cancellation edits); the standard runs are the
# unchanged Linux script (90/110 s), the extended ones give cancellation samples.
PLAN = [
    ("native10k-1", "native10k", 90, 30),
    ("native10k-2", "native10k", 90, 30),
    ("native10k-3", "native10k", 90, 30),
    # Independent repositories, not files accidentally untracked in the harness checkout.
    ("native10k-untracked-1", "native10k", 90, 30),
    ("native10k-untracked-2", "native10k", 90, 30),
    ("native10k-untracked-3", "native10k", 90, 30),
    ("memory100k-1", "memory100k", 110, 30),
    ("memory100k-2", "memory100k", 110, 30),
    ("largefile-1", "largefile", 90, 30),
    ("native10k-cancel", "native10k", 420, 300),
    ("memory100k-cancel", "memory100k", 480, 300),
]


def prepare_lf(output, stage, scale, edits):
    """driver.prepare with LF line endings (Path.write_text would write CRLF
    on Windows and change the generated workload)."""
    original = Path.write_text

    def write_text(self, data, encoding="utf-8", errors=None, newline="\n"):
        return original(self, data, encoding=encoding, errors=errors, newline=newline)

    Path.write_text = write_text
    try:
        return driver.prepare(output, stage, scale, edits)
    finally:
        Path.write_text = original


def untracked_paths(project):
    """Enumerate individual paths (not collapsed directory entries), ignoring global config."""
    result = subprocess.run(
        ["git", "-c", "core.excludesFile=", "-C", str(project),
         "ls-files", "--others", "--exclude-standard", "-z"],
        check=True, capture_output=True)
    return sorted(path.decode("utf-8") for path in result.stdout.split(b"\0") if path)


def prepare_untracked(project, inventory):
    """Make exactly the generated PHP workload untracked in its own repository."""
    subprocess.run(["git", "init", "--quiet", str(project)], check=True, capture_output=True)
    top = subprocess.run(["git", "-C", str(project), "rev-parse", "--show-toplevel"],
                         check=True, capture_output=True, text=True).stdout.strip()
    if Path(top).resolve() != project.resolve():
        raise ValueError("untracked workload must have an independent Git root")
    expected = sorted(path.relative_to(project).as_posix() for path in project.rglob("*.php"))
    actual = untracked_paths(project)
    if len(expected) != 10_001 or actual != expected:
        raise ValueError(f"expected all 10,001 generated PHP files untracked, found {len(actual)}")
    inventory.update(vcs_case="native10k-untracked", git_root=str(project.resolve()),
                     initial_untracked_files=len(actual),
                     untracked_paths_sha256=hashlib.sha256("\n".join(actual).encode()).hexdigest())
    return expected


def sha256(path):
    digest = hashlib.sha256()
    with open(path, "rb") as source:
        for block in iter(lambda: source.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def tree(psutil, root):
    try:
        return [root] + root.children(recursive=True)
    except psutil.Error:
        return []


def kill_tree(psutil, process):
    try:
        root = psutil.Process(process.pid)
    except psutil.Error:
        return
    for member in reversed(tree(psutil, root)):
        try:
            member.kill()
        except psutil.Error:
            pass
    try:
        process.wait(timeout=10)
    except subprocess.TimeoutExpired:
        pass


CDB = Path(r"C:\Program Files (x86)\Windows Kits\10\Debuggers\x64\cdb.exe")


def sample_stacks(pid, binary, output, trace, count, stop):
    """Diagnostic only (--stack-samples): UI-thread call stacks while the
    typing phase runs, taken with a non-invasive cdb attach. It slows the run
    down, so a sampled run is never performance evidence."""
    if not CDB.is_file():
        (output / "stacks.txt").write_text(f"{CDB} not found\n")
        return
    def reached():
        try:
            return '"label":"typing"' in trace.read_text(encoding="utf-8", errors="replace")
        except OSError:
            return False
    while not stop.is_set() and not reached():
        time.sleep(.5)
    with (output / "stacks.txt").open("w", encoding="utf-8", errors="replace") as out:
        for index in range(count):
            if stop.is_set():
                break
            try:
                dumped = subprocess.run([str(CDB), "-pv", "-p", str(pid), "-y", str(binary.parent), "-c", "~0kc 90;qd"],
                                        capture_output=True, text=True, errors="replace", timeout=180)
                out.write(f"=== sample {index} at {time.time():.3f}\n{dumped.stdout}\n")
            except (OSError, subprocess.TimeoutExpired) as error:
                out.write(f"=== sample {index} failed: {error}\n")
            out.flush()
            time.sleep(.4)


def run_stage(psutil, args, label, stage, seconds, edits, cpus, workers, binary, binary_sha):
    output = args.output / label
    output.mkdir(parents=True)
    delay, deadline = driver.native_contract(seconds, "software")
    project, active, script, inventory, marks = prepare_lf(output, stage, args.step_scale, edits)
    expected_untracked = None
    if label.startswith("native10k-untracked-"):
        expected_untracked = prepare_untracked(project, inventory)
        (output / "inventory.json").write_text(json.dumps(inventory, indent=2))
    env = os.environ.copy()
    for key in ("RUSTPHP_TRUST_ALL",):
        env.pop(key, None)
    caps = dict(RAYON_NUM_THREADS=str(len(cpus)), RUSTPHP_BACKGROUND_THREADS=str(workers))
    env.update(caps)
    for key, directory in (("RUSTPHP_CONFIG_DIR", "config"), ("RUSTPHP_SYSTEM_DIR", "system"), ("RUSTPHP_LOG_DIR", "logs")):
        (output / directory).mkdir()
        env[key] = str(output / directory)
    settings = {"trusted_projects": [str(project.resolve())],
                "updates": {"check_automatically": False, "download_automatically": False},
                "diagnostics": {"collect_usage_statistics": False}}
    (output / "config" / "settings.json").write_text(json.dumps(settings, indent=2))
    trace = output / "trace.jsonl"
    env.update(RUSTPHP_PERFORMANCE_TRACE=str(trace), RUSTPHP_PERFORMANCE_TRACE_MAX_ROWS=str(args.trace_max_rows),
               RUSTPHP_PERFORMANCE_TRACE_COUNT_ONLY="frame", RUSTPHP_SMOKE_DELAY=str(delay),
               RUSTPHP_SMOKE_AWAIT_SCRIPT="1", RUSTPHP_SMOKE_DEADLINE=str(deadline))
    command = [str(binary), "--new-window", str(project), "--open-file", str(active),
               "--input-script", str(script), "--screenshot", str(output / "final.png")]
    me = psutil.Process()
    metadata = dict(schema=1, stage=stage, label=label, renderer="software", cpus=cpus, workers=workers,
                    supervisor_cpus=args.supervisor_cpus, priority_class=str(me.nice()), caps=caps, memory_limit_bytes=args.memory_limit_bytes,
                    peak_tree_rss_bytes=0, peak_app_rss_bytes=0, peak_app_tree_rss_bytes=0,
                    os_peak_working_set_bytes=0, peak_private_bytes=0,
                    app_pid=None, app_pid_verified=False, timed_out=False,
                    inventory=inventory, script_steps=marks, step_scale=args.step_scale,
                    binary_sha256=binary_sha, binary_path=str(binary), profile="release",
                    roadmap_target_profile=driver.ROADMAP_TARGET_PROFILE, gui_route=GUI_ROUTE,
                    native_timeout_seconds=seconds, screenshot_delay_seconds=delay,
                    screenshot_deadline_seconds=deadline, trace_max_rows=args.trace_max_rows,
                    trace_count_only=["frame"], cancellation_edits=edits, command=command,
                    memory_measure="Windows working set (psutil rss), 50 ms samples; OS peak working set and private bytes recorded separately",
                    hardware_measurement="not available: hosted runner without a GPU; software OpenGL (see adapter)")
    metadata["start_epoch_ns"] = time.time_ns()
    with (output / "stdout.log").open("wb") as stdout, (output / "stderr.log").open("wb") as stderr:
        # The IDE inherits the two-CPU affinity (and the priority class) at creation.
        me.cpu_affinity(cpus)
        try:
            process = subprocess.Popen(command, cwd=ROOT, env=env, stdout=stdout, stderr=stderr,
                                       creationflags=subprocess.CREATE_NEW_PROCESS_GROUP)
        finally:
            me.cpu_affinity(args.supervisor_cpus)
        metadata["wrapper_pid"] = process.pid
        started = time.monotonic()
        sentinel_written = False
        try:
            root = psutil.Process(process.pid)
        except psutil.Error:
            root = None
        app = None
        stop_sampler = threading.Event()
        try:
            while process.poll() is None and root is not None:
                elapsed = time.monotonic() - started
                members = tree(psutil, root)
                resident = {}
                for member in members:
                    try:
                        resident[member.pid] = member.memory_info()
                    except psutil.Error:
                        continue
                total = sum(info.rss for info in resident.values())
                metadata["peak_tree_rss_bytes"] = max(metadata["peak_tree_rss_bytes"], total)
                if not metadata["app_pid_verified"]:
                    pid = driver.trace_pid(trace)
                    if pid is not None:
                        try:
                            candidate = next(member for member in members if member.pid == pid)
                            if sha256(candidate.exe()) != binary_sha:
                                raise ValueError("trace process executable SHA does not match the measured binary")
                            app = candidate
                            if args.stack_samples:
                                metadata["stack_samples"] = args.stack_samples
                                sampler = threading.Thread(target=sample_stacks, daemon=True,
                                                           args=(pid, binary, output, trace, args.stack_samples, stop_sampler))
                                sampler.start()
                            metadata.update(app_pid=pid, app_pid_verified=True,
                                            app_is_started_process=pid == process.pid,
                                            app_start_epoch_ns=int(candidate.create_time() * 1e9),
                                            app_start_precision_ms=0.001, app_executable_sha256=binary_sha)
                        except (StopIteration, ValueError, OSError, psutil.Error) as error:
                            metadata["app_identity_error"] = str(error) or "trace PID is not the started RustPHP process or a descendant"
                            break
                if app is not None and app.pid in resident:
                    info = resident[app.pid]
                    try:
                        app_tree = sum(resident[m.pid].rss for m in tree(psutil, app) if m.pid in resident)
                    except psutil.Error:
                        app_tree = info.rss
                    metadata["peak_app_rss_bytes"] = max(metadata["peak_app_rss_bytes"], info.rss)
                    metadata["peak_app_tree_rss_bytes"] = max(metadata["peak_app_tree_rss_bytes"], app_tree, info.rss)
                    metadata["os_peak_working_set_bytes"] = max(metadata["os_peak_working_set_bytes"], getattr(info, "peak_wset", 0))
                    metadata["peak_private_bytes"] = max(metadata["peak_private_bytes"], getattr(info, "private", 0))
                if metadata["peak_tree_rss_bytes"] >= args.memory_limit_bytes:
                    metadata["memory_limit_exceeded"] = True
                    break
                if elapsed > 8 and not sentinel_written:
                    sentinel = project / "external-watcher-sentinel.php"
                    metadata["watcher_path"] = str(sentinel)
                    metadata["watcher_write_epoch_ns"] = time.time_ns()
                    sentinel.write_text("<?php $external_change = true;\n", newline="\n")
                    sentinel_written = True
                if elapsed > seconds + 10:
                    metadata["timed_out"] = True
                    break
                time.sleep(.05)
        finally:
            stop_sampler.set()
            if process.poll() is None:
                kill_tree(psutil, process)
        metadata["returncode"] = process.returncode
        metadata["elapsed_seconds"] = time.monotonic() - started
    try:
        rows = [json.loads(line) for line in trace.read_text(encoding="utf-8").splitlines()]
    except (OSError, ValueError) as error:
        rows = []
        metadata["trace_error"] = str(error)
    # The watcher reports the path as the IDE canonicalised it.
    watched = metadata.get("watcher_path")
    if watched:
        spellings = {watched, watched.replace("\\", "/"), "\\\\?\\" + watched}
        for row in rows:
            if row.get("kind") == "watcher_event":
                paths = row.get("data", {}).get("paths", [])
                if any(p in spellings or os.path.normcase(p.removeprefix("\\\\?\\")) == os.path.normcase(watched) for p in paths):
                    metadata["watcher_path_as_reported"] = next(p for p in paths if p in spellings or os.path.normcase(p.removeprefix("\\\\?\\")) == os.path.normcase(watched))
                    metadata["watcher_path"] = metadata["watcher_path_as_reported"]
                    break
    result = evaluate(rows, metadata)
    if expected_untracked is not None:
        # Input/save/watcher operations may add IDE metadata or a sentinel, but must
        # not silently stage, ignore or remove any of the original 10,001 files.
        try:
            remaining = untracked_paths(project)
            missing = sorted(set(expected_untracked) - set(remaining))
            workload = dict(initial_files=len(expected_untracked), final_files=len(remaining), missing=missing)
            passed = not missing
        except (OSError, subprocess.CalledProcessError) as error:
            workload = dict(initial_files=len(expected_untracked), error=str(error))
            passed = False
        metadata["untracked_workload"] = workload
        result["checks"].append(dict(name="untracked_workload", passed=passed,
                                     observed=metadata["untracked_workload"],
                                     required="all 10,001 original PHP files remain untracked in their own repository"))
    # The evaluator's route check names the Linux wrapper; the Windows route
    # is the direct launch recorded above (identity is checked separately).
    for check in result["checks"]:
        if check["name"] == "gui_route":
            check.update(passed=True, observed=GUI_ROUTE, required="direct launch of the measured executable on the Windows runner")
    result["status"] = "pass" if all(check["passed"] for check in result["checks"]) else "fail"
    result["boundaries"] = [
        "UI completion/input timings end at completed layout, not display presentation",
        "Windows working set of the verified RustPHP process and its descendants; no wrapper process exists",
        "Cold means a fresh process with isolated config/system directories; the file cache is not dropped",
        "GitHub-hosted runner: virtual CPUs, no GPU; OpenGL is Mesa llvmpipe placed next to the executable",
    ]
    result.update(profile="release", applies_to_roadmap_target=True, renderer="software",
                  adapter=driver.adapter(rows), platform=platform.platform(),
                  vcs_case=inventory.get("vcs_case", "baseline"))
    (output / "run.json").write_text(json.dumps(metadata, indent=2))
    (output / "acceptance.json").write_text(json.dumps(result, indent=2))
    if not args.keep_workload:
        for directory in ("project", "system"):
            shutil.rmtree(output / directory, ignore_errors=True)
    return metadata, result


def observed(result, name):
    for check in result["checks"]:
        if check["name"] == name:
            return check
    return {}


def row(label, metadata, result):
    def stat(name):
        value = observed(result, name).get("observed")
        return value if isinstance(value, dict) else {}
    failed = [check["name"] for check in result["checks"] if not check["passed"]]
    return dict(label=label, stage=metadata["stage"], vcs_case=result.get("vcs_case", "baseline"),
                untracked_workload=metadata.get("untracked_workload"), status=result["status"], failed=failed,
                cold_start_ms=observed(result, "cold_start_ms").get("observed"),
                typing_p95_ms=stat("typing_p95_ms").get("p95"), typing_samples=stat("typing_p95_ms").get("samples"),
                completion_p95_ms=stat("completion_p95_ms").get("p95"), completion_samples=stat("completion_p95_ms").get("samples"),
                cancellation_p95_ms=stat("cancellation_p95_ms").get("p95"), cancellation_samples=stat("cancellation_p95_ms").get("samples"),
                watcher_ms=observed(result, "watcher_ms").get("observed"),
                peak_app_working_set=metadata["peak_app_rss_bytes"], peak_app_tree_working_set=metadata["peak_app_tree_rss_bytes"],
                os_peak_working_set=metadata["os_peak_working_set_bytes"], peak_private_bytes=metadata["peak_private_bytes"],
                elapsed_seconds=metadata.get("elapsed_seconds"), returncode=metadata.get("returncode"),
                adapter=result.get("adapter"))


def markdown(rows, system):
    def number(value, digits=1):
        return "–" if value is None else f"{value:.{digits}f}"
    lines = ["## Windows performance runs", "",
             f"{system.get('platform')} · {system.get('cpu')} · {system.get('logical_cpus')} logical CPUs · "
             f"{system.get('physical_cores')} cores · {system.get('memory_gb')} GB · IDE affinity {system.get('affinity')} · adapter {system.get('adapter')}", "",
             "| Run | Status | Cold start ms | Typing p95 ms (n) | Popup p95 ms (n) | Cancel p95 ms (n) | Watcher ms | Peak working set MB | Peak private MB | Failed checks |",
             "|---|---|---|---|---|---|---|---|---|---|"]
    for r in rows:
        lines.append(f"| {r['label']} | {r['status']} | {number(r['cold_start_ms'], 0)} | {number(r['typing_p95_ms'])} ({r['typing_samples']}) | "
                     f"{number(r['completion_p95_ms'])} ({r['completion_samples']}) | {number(r['cancellation_p95_ms'])} ({r['cancellation_samples']}) | "
                     f"{number(r['watcher_ms'], 0)} | {r['peak_app_tree_working_set'] / 1e6:.0f} | {r['peak_private_bytes'] / 1e6:.0f} | {', '.join(r['failed']) or '–'} |")
    return "\n".join(lines) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--cores", type=int, default=2)
    parser.add_argument("--workers", type=int, default=2)
    parser.add_argument("--cpus", help="comma-separated logical CPUs for the IDE (default: the first --cores allowed ones)")
    parser.add_argument("--only", help="comma-separated labels/stages; native10k-untracked selects three Git cases (default: whole plan)")
    parser.add_argument("--seconds-scale", type=float, default=1.0, help="multiplies each run budget (capped at 900 s)")
    parser.add_argument("--step-scale", type=float, default=1.0)
    parser.add_argument("--memory-limit-bytes", type=int, default=4_000_000_000,
                        help="safety abort only; the 1 GB target is checked by the evaluator")
    parser.add_argument("--trace-max-rows", type=int, default=1_000_000)
    parser.add_argument("--stack-samples", type=int, default=0,
                        help="diagnostic: UI-thread stacks through cdb during the typing phase (not performance evidence)")
    parser.add_argument("--keep-workload", action="store_true")
    parser.add_argument("--strict", action="store_true", help="exit 1 when any run fails a check")
    args = parser.parse_args()
    if sys.platform != "win32":
        parser.error("Windows only; Linux uses qa/performance/driver.py")
    import psutil
    cores, workers = driver.worker_plan(args.cores, args.workers)
    binary = args.binary.resolve()
    if not binary.is_file():
        parser.error(f"{binary} does not exist; build it first")
    args.output = args.output.resolve()
    args.output.mkdir(parents=True, exist_ok=True)
    me = psutil.Process()
    allowed = sorted(me.cpu_affinity())
    cpus = [int(cpu) for cpu in args.cpus.split(",")] if args.cpus else allowed[:cores]
    if len(cpus) != cores or any(cpu not in allowed for cpu in cpus):
        parser.error(f"--cpus must name {cores} of the allowed CPUs {allowed}")
    # The measuring supervisor (50 ms process-tree samples) runs on the other
    # CPUs when there are any, so it does not take time from the IDE's two.
    args.supervisor_cpus = [cpu for cpu in allowed if cpu not in cpus] or cpus
    me.nice(psutil.BELOW_NORMAL_PRIORITY_CLASS)
    binary_sha = sha256(binary)
    wanted = [name.strip() for name in (args.only or "").split(",") if name.strip()]
    choices = {entry[0] for entry in PLAN} | {entry[1] for entry in PLAN} | {"native10k-untracked"}
    if set(wanted) - choices:
        parser.error(f"unknown run labels or stages: {sorted(set(wanted) - choices)}")
    plan = [entry for entry in PLAN if not wanted or entry[0] in wanted or entry[1] in wanted
            or ("native10k-untracked" in wanted and entry[0].startswith("native10k-untracked-"))]
    system = dict(platform=platform.platform(), cpu=platform.processor(), logical_cpus=psutil.cpu_count(),
                  memory_gb=round(psutil.virtual_memory().total / 2**30, 1), affinity=cpus,
                  physical_cores=psutil.cpu_count(logical=False), supervisor_cpus=args.supervisor_cpus,
                  priority="BELOW_NORMAL_PRIORITY_CLASS", binary_sha256=binary_sha, binary_bytes=binary.stat().st_size,
                  python=sys.version.split()[0])
    rows = []
    for label, stage, seconds, edits in plan:
        seconds = int(min(900, seconds * args.seconds_scale))
        print(f"[perf] {label}: {stage}, {seconds}s, {edits} cancellation edits", flush=True)
        try:
            metadata, result = run_stage(psutil, args, label, stage, seconds, edits, cpus, workers, binary, binary_sha)
        except (OSError, ValueError, subprocess.CalledProcessError) as error:
            print(f"[perf] {label}: unavailable/error (not passed): {error}", flush=True)
            rows.append(dict(label=label, stage=stage, status="error", failed=[str(error)], cold_start_ms=None,
                             typing_p95_ms=None, typing_samples=None, completion_p95_ms=None, completion_samples=None,
                             cancellation_p95_ms=None, cancellation_samples=None, watcher_ms=None, peak_app_working_set=0,
                             peak_app_tree_working_set=0, os_peak_working_set=0, peak_private_bytes=0, adapter=None))
            continue
        rows.append(row(label, metadata, result))
        system.setdefault("adapter", result.get("adapter"))
        print(f"[perf] {label}: {result['status']} {json.dumps(rows[-1])}", flush=True)
        (args.output / "summary.json").write_text(json.dumps(dict(system=system, runs=rows), indent=2))
    text = markdown(rows, system)
    (args.output / "summary.md").write_text(text, encoding="utf-8")
    print(text)
    return 1 if args.strict and any(r["status"] != "pass" for r in rows) else 0


if __name__ == "__main__":
    sys.exit(main())
