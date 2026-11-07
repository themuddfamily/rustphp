#!/usr/bin/env python3
"""IDE memory profile on a real PHP project (roadmap "Performance").

Opens a project headlessly through scripts/smoke.sh (private Xvfb, release
build by default), follows the IDE's performance trace until project indexing
finished, keeps sampling for --settle seconds of idle analysis, and records
the RustPHP process RSS over time (Linux /proc, the verified trace PID and its
descendants; Xvfb and the wrapper are excluded).

The project is hard-link copied into the output directory first, so files
the IDE creates (.rustphp/) never land in the source checkout.

  python3 qa/performance/ide_memory.py --project ~/.local/share/rustphp-tools/laravel-app \\
      --output "$TMPDIR/ide-memory-laravel" [--profile release] [--timeout 600] [--settle 20]

Run it under the shared caps (nice, taskset); it starts no build.
"""
import argparse
import json
import os
import shutil
import signal
import subprocess
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SMOKE = ROOT / "scripts/smoke.sh"


def rss_tree(pid):
    parents, resident = {}, {}
    for entry in Path("/proc").iterdir():
        if not entry.name.isdigit():
            continue
        try:
            fields = dict(line.split(":", 1) for line in (entry / "status").read_text().splitlines() if ":" in line)
            parents[int(entry.name)] = int(fields["PPid"].strip())
            resident[int(entry.name)] = int(fields.get("VmRSS", "0 kB").split()[0]) * 1024
        except (OSError, ValueError, KeyError):
            continue
    owned = {pid}
    while True:
        grown = owned | {p for p, parent in parents.items() if parent in owned}
        if grown == owned:
            break
        owned = grown
    return resident.get(pid, 0), sum(resident.get(p, 0) for p in owned)


def read_trace(path, offset, rows):
    try:
        with path.open() as source:
            source.seek(offset)
            for line in source:
                if not line.endswith("\n"):
                    break
                offset += len(line)
                try:
                    rows.append(json.loads(line))
                except ValueError:
                    pass
    except OSError:
        pass
    return offset


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--project", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--profile", default="release")
    parser.add_argument("--timeout", type=int, default=600)
    parser.add_argument("--settle", type=float, default=20.0)
    parser.add_argument("--open-file", help="project-relative file to open (its analysis is measured too)")
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=False)
    project = output / "project"
    subprocess.run(["cp", "-al", str(args.project.resolve()), str(project)], check=True)
    shutil.rmtree(project / ".rustphp", ignore_errors=True)
    env = os.environ.copy()
    for key, name in (("RUSTPHP_CONFIG_DIR", "config"), ("RUSTPHP_SYSTEM_DIR", "system"), ("RUSTPHP_LOG_DIR", "logs")):
        (output / name).mkdir()
        env[key] = str(output / name)
    settings = {"trusted_projects": [str(project)],
                "updates": {"check_automatically": False, "download_automatically": False},
                "diagnostics": {"collect_usage_statistics": False}}
    (output / "config" / "settings.json").write_text(json.dumps(settings, indent=2))
    trace = output / "trace.jsonl"
    env.update(RUSTPHP_PERFORMANCE_TRACE=str(trace), RUSTPHP_PERFORMANCE_TRACE_COUNT_ONLY="frame",
               RUSTPHP_SMOKE_PROFILE=args.profile, RUSTPHP_SMOKE_TIMEOUT=str(args.timeout),
               RUSTPHP_SMOKE_DELAY=str(args.timeout - 10), RUSTPHP_SMOKE_DEADLINE=str(args.timeout - 5),
               RUSTPHP_SMOKE_UNTRUSTED="1", RUSTPHP_SMOKE_AWAIT_SCRIPT="1")
    # The screenshot waits for this script, so the IDE keeps running until
    # indexing settled and the probe stops it.
    script = output / "input.txt"
    script.write_text(f"wait {args.timeout - 20}\n")
    for key in ("DISPLAY", "WAYLAND_DISPLAY", "RUSTPHP_TRUST_ALL"):
        env.pop(key, None)
    started = time.time()
    command = [str(SMOKE), "--new-window", str(project), "--input-script", str(script),
               "--screenshot", str(output / "final.png")]
    if args.open_file:
        command[3:3] = ["--open-file", str(project / args.open_file)]
    process = subprocess.Popen(command,
                               cwd=ROOT, env=env, stdout=(output / "smoke.log").open("wb"),
                               stderr=subprocess.STDOUT, start_new_session=True)
    rows, offset, samples = [], 0, []
    pid = None
    indexed_at = None
    files = 0
    try:
        while process.poll() is None and time.time() - started < args.timeout + 15:
            offset = read_trace(trace, offset, rows)
            if pid is None and rows:
                pid = rows[0].get("pid")
            if pid and Path(f"/proc/{pid}").exists():
                app, tree = rss_tree(pid)
                samples.append({"t": round(time.time() - started, 2), "app": app, "app_tree": tree})
            for row in rows:
                if row.get("kind") == "index":
                    data = row.get("data", {})
                    files = max(files, data.get("files", 0))
                    if not data.get("busy") and data.get("files", 0) > 0 and indexed_at is None:
                        indexed_at = time.time() - started
            if indexed_at is not None and time.time() - started > indexed_at + args.settle:
                break
            time.sleep(0.25)
    finally:
        if process.poll() is None:
            os.killpg(process.pid, signal.SIGTERM)
            try:
                process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                os.killpg(process.pid, signal.SIGKILL)
    read_trace(trace, offset, rows)
    analyses = [r for r in rows if r.get("kind") == "analysis_end"]
    peak = max(samples, key=lambda s: s["app_tree"]) if samples else None
    after_index = [s for s in samples if indexed_at is not None and s["t"] >= indexed_at]
    result = {
        "schema": 1, "project": str(args.project), "profile": args.profile,
        "app_pid": pid, "files_indexed": files,
        "indexed_after_s": None if indexed_at is None else round(indexed_at, 1),
        "peak_app_tree_rss_mb": None if peak is None else peak["app_tree"] // 2**20,
        "peak_at_s": None if peak is None else peak["t"],
        "settled_app_tree_rss_mb": after_index[-1]["app_tree"] // 2**20 if after_index else None,
        "analysis_runs": len(analyses), "samples": len(samples),
        "boundary": "wall time includes Xvfb/wrapper start; RSS is the verified RustPHP PID tree",
    }
    (output / "samples.json").write_text(json.dumps(samples))
    (output / "result.json").write_text(json.dumps(result, indent=2))
    shutil.rmtree(project, ignore_errors=True)
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
