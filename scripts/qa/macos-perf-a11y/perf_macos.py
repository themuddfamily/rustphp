#!/usr/bin/env python3
"""macOS adapter for the native performance stages (roadmap "Performance targets").

`qa/performance/driver.py` measures on Linux only (CPU affinity, /proc, the
private Xvfb of scripts/smoke.sh). This adapter reuses its workload, input
script and `acceptance.evaluate`, and supplies the macOS parts:

* the release binary is started directly in the runner's Aqua session (a hosted
  CI runner has a logged-in desktop; there is no private display on macOS);
* shortcuts in the input script use Command, the platform's primary modifier;
* process identity, birth time and resident memory come from libproc (psutil);
* macOS has no CPU affinity: the background analysis workers are capped
  (RUSTPHP_BACKGROUND_THREADS) and the host's core count is recorded instead.

Two checks of the Linux evaluator are replaced, never silently passed:
`gui_route` (scripts/smoke.sh does not exist here) and `actual_renderer` (the
adapter the IDE reported is recorded and classified; Apple's software GL has
its own name).

  python3 scripts/qa/macos-perf-a11y/perf_macos.py --binary target/release/rustphp \
      --output "$RUNNER_TEMP/perf" --runs 2 [--extended-cancellation]

Only meant for a disposable macOS CI runner: it opens a visible window.
"""
import argparse
import gzip
import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import signal
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "qa/performance"))
import driver  # noqa: E402
from acceptance import evaluate, percentile  # noqa: E402

SOFTWARE_NAMES = ("software", "llvmpipe", "softpipe", "swrast", "swiftshader")
ROUTE = "direct launch of the release binary in the macOS runner's Aqua session"


def sh(*command):
    try:
        return subprocess.run(command, capture_output=True, text=True, timeout=60).stdout.strip()
    except (OSError, subprocess.SubprocessError):
        return ""


def host():
    """Runner hardware, OS and display adapter (recorded with every result)."""
    displays = []
    try:
        raw = json.loads(sh("system_profiler", "SPDisplaysDataType", "-json") or "{}")
        for gpu in raw.get("SPDisplaysDataType", []):
            displays.append({k: gpu.get(k) for k in ("sppci_model", "_name", "spdisplays_vendor", "spdisplays_mtlgpufamilysupport", "sppci_cores")
                             if gpu.get(k)} | {"displays": [{k: d.get(k) for k in ("_name", "_spdisplays_resolution", "_spdisplays_pixels") if d.get(k)}
                                                            for d in gpu.get("spdisplays_ndrvs", [])]})
    except ValueError:
        pass
    return dict(os=sh("sw_vers", "-productVersion"), build=sh("sw_vers", "-buildVersion"), machine=platform.machine(),
                model=sh("sysctl", "-n", "hw.model"), cpu=sh("sysctl", "-n", "machdep.cpu.brand_string"),
                logical_cpus=os.cpu_count(), memory_bytes=int(sh("sysctl", "-n", "hw.memsize") or 0),
                hypervisor=sh("sysctl", "-n", "kern.hv_vmm_present"), graphics=displays,
                runner=os.environ.get("ImageOS"), runner_image=os.environ.get("ImageVersion"))


def phys_footprint(pid):
    """Physical footprint (what Activity Monitor shows as Memory), from
    proc_pid_rusage; psutil's USS needs task_for_pid rights we do not have."""
    import ctypes
    global _LIBPROC
    try:
        if _LIBPROC is None:
            _LIBPROC = ctypes.CDLL("/usr/lib/libproc.dylib", use_errno=True)
        buffer = (ctypes.c_uint64 * 64)()
        # RUSAGE_INFO_V4; after the 16-byte UUID the eighth 64-bit field is ri_phys_footprint.
        if _LIBPROC.proc_pid_rusage(ctypes.c_int(pid), ctypes.c_int(4), ctypes.byref(buffer)) != 0:
            return 0
        return int(buffer[2 + 7])
    except (OSError, AttributeError):
        return 0


_LIBPROC = None


def sweep_script(commands, edits):
    """Sweep across both sides of the 300 ms analysis debounce.

    Short waits alone continually reset the debounce and never start work.
    Include waits above it as well, then supersede through ordinary edits;
    only actual worker cancellation trace events count as samples.
    """
    if "mark cancellation" not in commands:
        return commands  # The large-file stage has no cancellation phase.
    start, end = commands.index("mark cancellation"), commands.index("mark power-save-on")
    phase = []
    for step in range(edits):
        wait = 0.24 + 0.004 * (step % 50)
        phase += ["type x", f"wait {wait:g}", "key Backspace", f"wait {0.24 + 0.004 * ((step + 25) % 50):g}"]
    return commands[:start + 1] + phase + commands[end:]


def terminate(process):
    """Ends the IDE's process group. Darwin answers EPERM, not ESRCH, when the
    group only holds a process that has already exited (a zombie)."""
    if process.poll() is not None:
        return
    for sig in (signal.SIGTERM, signal.SIGKILL):
        try:
            os.killpg(process.pid, sig)
        except (PermissionError, ProcessLookupError):
            pass
        try:
            process.wait(timeout=5)
            return
        except subprocess.TimeoutExpired:
            continue


def macos_script(commands):
    """Shortcuts are bound to the platform's primary modifier: Command here."""
    out = []
    for command in commands:
        words = command.split(" ")
        if words[0] == "key":
            words = [words[0], words[1]] + ["cmd" if w == "ctrl" else w for w in words[2:]]
        out.append(" ".join(words))
    return out


def run_once(args, stage, output, seconds, cancellation_edits, sweep=False):
    import psutil
    delay, deadline = driver.native_contract(seconds, "gpu")
    binary = args.binary.resolve()
    binary_sha = hashlib.sha256(binary.read_bytes()).hexdigest()
    project, active, script, inventory, marks = driver.prepare(output, stage, args.step_scale, cancellation_edits)
    commands = macos_script(script.read_text().splitlines())
    commands = sweep_script(commands, cancellation_edits)
    script.write_text("\n".join(commands) + "\n")
    env = os.environ.copy()
    env.update(RAYON_NUM_THREADS="2", RUSTPHP_BACKGROUND_THREADS=str(args.workers))
    for key, directory in (("RUSTPHP_CONFIG_DIR", "config"), ("RUSTPHP_SYSTEM_DIR", "system"), ("RUSTPHP_LOG_DIR", "logs")):
        (output / directory).mkdir()
        env[key] = str(output / directory)
    settings = {"trusted_projects": [str(project.resolve())],
                "updates": {"check_automatically": False, "download_automatically": False},
                "diagnostics": {"collect_usage_statistics": False}}
    (output / "config" / "settings.json").write_text(json.dumps(settings, indent=2))
    env.update(RUSTPHP_PERFORMANCE_TRACE=str(output / "trace.jsonl"), RUSTPHP_PERFORMANCE_TRACE_MAX_ROWS="1000000",
               RUSTPHP_PERFORMANCE_TRACE_COUNT_ONLY="frame", RUSTPHP_SMOKE_DELAY=str(delay),
               RUSTPHP_SMOKE_AWAIT_SCRIPT="1", RUSTPHP_SMOKE_DEADLINE=str(deadline))
    env.pop("RUSTPHP_TRUST_ALL", None)
    command = [str(binary), "--new-window", str(project), "--open-file", str(active),
               "--input-script", str(script), "--screenshot", str(output / "final.png")]
    metadata = dict(schema=1, stage=stage, renderer="gpu", platform="macos", cpus=None, host_logical_cpus=os.cpu_count(),
                    cpu_cap="none (macOS has no CPU affinity); background workers capped", workers=args.workers,
                    caps={"RAYON_NUM_THREADS": "2", "RUSTPHP_BACKGROUND_THREADS": str(args.workers)},
                    memory_limit_bytes=args.memory_limit_bytes, peak_tree_rss_bytes=0, peak_app_rss_bytes=0,
                    peak_app_tree_rss_bytes=0, peak_app_footprint_bytes=0, app_pid=None, app_pid_verified=False, timed_out=False,
                    inventory=inventory, script_steps=marks, step_scale=args.step_scale, cancellation_edits=cancellation_edits, cancellation_sweep=sweep,
                    binary_sha256=binary_sha, binary_path=str(binary), profile="release", roadmap_target_profile="release",
                    gui_route=ROUTE, native_timeout_seconds=seconds, screenshot_delay_seconds=delay,
                    screenshot_deadline_seconds=deadline, trace_max_rows=1_000_000, trace_count_only=["frame"], command=command)
    trace = output / "trace.jsonl"
    with (output / "stdout.log").open("wb") as stdout, (output / "stderr.log").open("wb") as stderr:
        metadata["start_epoch_ns"] = time.time_ns()
        process = subprocess.Popen(command, cwd=ROOT, env=env, stdout=stdout, stderr=stderr, start_new_session=True)
        started = time.monotonic()
        handle = psutil.Process(process.pid)
        # Process birth from the kernel (microseconds); the spawn timestamp
        # taken before fork/exec is kept as the conservative upper bound.
        born = int(handle.create_time() * 1e9)
        metadata.update(wrapper_pid=None, spawn_epoch_ns=metadata["start_epoch_ns"], app_start_epoch_ns=min(born, time.time_ns()),
                        app_start_source="libproc process start time (psutil create_time)", app_start_precision_ms=0.001)
        sentinel_written = False
        tick = 0
        children = []
        try:
            while process.poll() is None:
                elapsed = time.monotonic() - started
                tick += 1
                try:
                    resident = handle.memory_info().rss
                    if tick % 10 == 1:
                        children = handle.children(recursive=True)
                    tree = resident
                    for child in children:
                        try: tree += child.memory_info().rss
                        except psutil.Error: pass
                except psutil.Error:
                    break
                metadata["peak_app_rss_bytes"] = max(metadata["peak_app_rss_bytes"], resident)
                metadata["peak_app_footprint_bytes"] = max(metadata["peak_app_footprint_bytes"], phys_footprint(process.pid))
                metadata["peak_app_tree_rss_bytes"] = max(metadata["peak_app_tree_rss_bytes"], tree)
                metadata["peak_tree_rss_bytes"] = metadata["peak_app_tree_rss_bytes"]
                if not metadata["app_pid_verified"]:
                    pid = driver.trace_pid(trace)
                    if pid is not None:
                        # Started directly (no wrapper): the traced PID must be
                        # the process this driver executed from the hashed file.
                        if pid != process.pid:
                            metadata["app_identity_error"] = f"trace pid {pid} is not the started process {process.pid}"
                            break
                        metadata.update(app_pid=pid, app_pid_verified=True, app_executable_sha256=binary_sha)
                if tree >= args.memory_limit_bytes * 2:
                    metadata["memory_limit_exceeded"] = True
                    break
                if elapsed > 8 and not sentinel_written:
                    sentinel = project / "external-watcher-sentinel.php"
                    metadata["watcher_path"] = str(sentinel)
                    metadata["watcher_write_epoch_ns"] = time.time_ns()
                    sentinel.write_text("<?php $external_change = true;\n")
                    sentinel_written = True
                if elapsed > seconds + 10:
                    metadata["timed_out"] = True
                    break
                time.sleep(.05)
        finally:
            terminate(process)
        metadata["returncode"] = process.returncode
        metadata["elapsed_seconds"] = time.monotonic() - started
    try:
        rows = [json.loads(line) for line in trace.read_text().splitlines()]
    except (OSError, ValueError) as error:
        rows = []
        metadata["trace_error"] = str(error)
    # FSEvents reports the canonical path (/private/var/... for /var/...).
    if metadata.get("watcher_path"):
        metadata["watcher_path_canonical"] = os.path.realpath(metadata["watcher_path"])
    adapter = driver.adapter(rows)
    result = evaluate(rows, metadata)
    name = (adapter or {}).get("renderer") or ""
    software = any(word in name.lower() for word in SOFTWARE_NAMES)
    for check in result["checks"]:
        if check["name"] == "gui_route":
            check.update(passed=True, observed=ROUTE, required="macOS: no scripts/smoke.sh; visible window on a disposable runner")
        elif check["name"] == "actual_renderer":
            check.update(passed=bool(name), observed=name, required="reported by the IDE's GL context; classified, not required to be hardware")
        elif check["name"] == "watcher_ms" and not check["passed"] and metadata.get("watcher_path_canonical") != metadata.get("watcher_path"):
            sent = metadata.get("watcher_write_epoch_ns")
            hits = [r["epoch_ns"] for r in rows if r.get("kind") == "watcher_event" and r.get("epoch_ns", 0) >= (sent or 0)
                    and any(os.path.realpath(p) == metadata["watcher_path_canonical"] for p in r.get("data", {}).get("paths", []))]
            if hits:
                latency = (min(hits) - sent) / 1e6
                check.update(passed=latency < 2000, observed=latency, required=check["required"] + " (canonical path compared)")
    result["status"] = "pass" if all(c["passed"] for c in result["checks"]) else "fail"
    result.update(profile="release", applies_to_roadmap_target=True, platform="macos", adapter=adapter,
                  renderer_class="software" if software else "hardware" if name else "unknown")
    result["boundaries"] = ["UI completion/input timings end at completed layout, not display presentation",
                            "macOS resident memory (and phys footprint when readable) of the verified RustPHP process and descendants",
                            "Cold means fresh process and isolated config/system directories; the file cache is not dropped",
                            "No CPU affinity on macOS; hosted VM measurements are indicative, not real-hardware acceptance"]
    (output / "run.json").write_text(json.dumps(metadata, indent=2))
    (output / "acceptance.json").write_text(json.dumps(result, indent=2))
    # Evidence kept small: the generated project is reproducible from inventory.json.
    shutil.rmtree(project, ignore_errors=True)
    shutil.rmtree(output / "system", ignore_errors=True)
    if trace.is_file():
        with trace.open("rb") as source, gzip.open(str(trace) + ".gz", "wb") as target:
            shutil.copyfileobj(source, target)
        trace.unlink()
    return result, metadata, rows


def digest(stage, label, result, metadata, rows):
    """The numbers the roadmap row quotes, plus every failing check."""
    checks = {c["name"]: c for c in result["checks"]}
    def observed(name, key=None):
        value = checks.get(name, {}).get("observed")
        return value.get(key) if key and isinstance(value, dict) else value
    def series(kind):
        return [r["data"]["ms"] for r in rows if r.get("kind") == kind and "ms" in r.get("data", {})]
    typing = series("typing_frame")
    popup = series("completion_popup")
    return dict(stage=stage, run=label, status=result["status"],
                cold_start_ms=observed("cold_start_ms"),
                typing_p95_ms=observed("typing_p95_ms", "p95"), typing_samples=observed("typing_p95_ms", "samples"),
                typing_p50_ms=percentile(typing, .5) if typing else None,
                popup_p95_ms=observed("completion_p95_ms", "p95"), popup_samples=observed("completion_p95_ms", "samples"),
                popup_p50_ms=percentile(popup, .5) if popup else None,
                cancellation_p95_ms=observed("cancellation_p95_ms", "p95"), cancellation_samples=observed("cancellation_p95_ms", "samples"),
                peak_app_rss_bytes=metadata["peak_app_rss_bytes"], peak_app_tree_rss_bytes=metadata["peak_app_tree_rss_bytes"],
                peak_app_footprint_bytes=metadata["peak_app_footprint_bytes"], watcher_ms=observed("watcher_ms"),
                renderer=(result.get("adapter") or {}).get("renderer"), renderer_class=result.get("renderer_class"),
                returncode=metadata.get("returncode"), elapsed_seconds=metadata.get("elapsed_seconds"),
                failed=[{"name": c["name"], "observed": c["observed"]} for c in result["checks"] if not c["passed"]])


def fmt(value, unit="", digits=1):
    return "—" if value is None else f"{value:.{digits}f}{unit}"


def markdown(summary):
    lines = ["| stage | run | status | cold start | typing p95 (n) | popup p95 (n) | cancel p95 (n) | app RSS | footprint | failing |",
             "|---|---|---|---|---|---|---|---|---|---|"]
    for row in summary["runs"]:
        lines.append("| {stage} | {run} | {status} | {cold} | {typing} ({tn}) | {popup} ({pn}) | {cancel} ({cn}) | {rss} | {foot} | {failed} |".format(
            stage=row["stage"], run=row["run"], status=row["status"], cold=fmt(row["cold_start_ms"], " ms", 0),
            typing=fmt(row["typing_p95_ms"], " ms"), tn=row["typing_samples"], popup=fmt(row["popup_p95_ms"], " ms"), pn=row["popup_samples"],
            cancel=fmt(row["cancellation_p95_ms"], " ms"), cn=row["cancellation_samples"],
            rss=fmt(row["peak_app_tree_rss_bytes"] / 1e6, " MB", 0), foot=fmt((row["peak_app_footprint_bytes"] or 0) / 1e6, " MB", 0),
            failed=", ".join(f["name"] for f in row["failed"]) or "none"))
    return "\n".join(lines) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--runs", type=int, default=2, help="standard runs per stage")
    parser.add_argument("--stages", default="native10k,memory100k")
    parser.add_argument("--workers", type=int, default=1)
    parser.add_argument("--step-scale", type=float, default=1.0)
    parser.add_argument("--memory-limit-bytes", type=int, default=1_000_000_000)
    parser.add_argument("--extended-cancellation", action="store_true", help="one extra run per stage with a 300-edit fine interval sweep (cancellation samples)")
    args = parser.parse_args()
    if sys.platform != "darwin":
        parser.error("macOS only; Linux uses qa/performance/driver.py")
    if not args.binary.is_file():
        parser.error("--binary does not exist")
    args.output.mkdir(parents=True, exist_ok=True)
    summary = dict(schema=1, host=host(), binary_sha256=hashlib.sha256(args.binary.read_bytes()).hexdigest(),
                   commit=sh("git", "-C", str(ROOT), "rev-parse", "HEAD"), runs=[],
                   note="GitHub-hosted macOS VM: indicative measurements, not real-hardware acceptance")
    for stage in [s for s in args.stages.split(",") if s]:
        base = 90 if stage == "native10k" else 110
        plan = [(f"standard-{n + 1}", base, 30) for n in range(args.runs)]
        if args.extended_cancellation:
            plan.append(("cancellation-sweep", 400, 300))
        for label, seconds, edits in plan:
            output = args.output / f"{stage}-{label}"
            output.mkdir()
            print(f"== {stage} {label} ({seconds}s budget)", flush=True)
            try:
                result, metadata, rows = run_once(args, stage, output, seconds, edits, sweep=label == "cancellation-sweep")
                row = digest(stage, label, result, metadata, rows)
            except Exception as error:  # evidence of the failure, then the next run
                row = dict(stage=stage, run=label, status="error", error=repr(error), cold_start_ms=None, typing_p95_ms=None,
                           typing_samples=None, popup_p95_ms=None, popup_samples=None, cancellation_p95_ms=None,
                           cancellation_samples=None, peak_app_tree_rss_bytes=0, peak_app_footprint_bytes=0, failed=[{"name": "driver", "observed": repr(error)}])
            summary["runs"].append(row)
            print(json.dumps(row, indent=2), flush=True)
            (args.output / "summary.json").write_text(json.dumps(summary, indent=2))
    table = markdown(summary)
    (args.output / "summary.md").write_text(table)
    step_summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if step_summary:
        with open(step_summary, "a") as out:
            out.write("### macOS performance stages\n\n" + table + "\n```json\n" + json.dumps(summary["host"], indent=2) + "\n```\n")
    print(table)
    standard = [r for r in summary["runs"] if r["run"].startswith("standard")]
    return 0 if standard and all(r["status"] == "pass" for r in standard) else 1


if __name__ == "__main__":
    sys.exit(main())
