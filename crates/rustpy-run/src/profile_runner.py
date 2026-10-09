"""RustPy profiler runner: executes a script or module under cProfile and
prints the statistics as JSON lines prefixed with ``##rustpy-profile##``.

Usage: profile_runner.py [-m] <script-or-module> [args...]
"""
import cProfile
import json
import os
import pstats
import runpy
import sys
import time
import traceback

PREFIX = "##rustpy-profile## "


def _emit(obj, out):
    out.write(PREFIX + json.dumps(obj, separators=(",", ":")) + "\n")


def main():
    argv = sys.argv[1:]
    mode = "script"
    if argv and argv[0] == "-m":
        mode = "module"
        argv = argv[1:]
    if not argv:
        sys.stderr.write("profile_runner: missing target\n")
        return 2
    target, rest = argv[0], argv[1:]
    real_stdout = sys.stdout
    exit_code = 0
    profiler = cProfile.Profile()
    start = time.perf_counter()
    try:
        if mode == "script":
            script = os.path.abspath(target)
            sys.argv = [script] + rest
            sys.path.insert(0, os.path.dirname(script))
            profiler.enable()
            try:
                runpy.run_path(script, run_name="__main__")
            finally:
                profiler.disable()
        else:
            sys.argv = [target] + rest
            sys.path.insert(0, os.getcwd())
            profiler.enable()
            try:
                runpy.run_module(target, run_name="__main__", alter_sys=True)
            finally:
                profiler.disable()
    except SystemExit as e:
        code = e.code
        if code is None:
            exit_code = 0
        elif isinstance(code, int):
            exit_code = code
        else:
            sys.stderr.write(str(code) + "\n")
            exit_code = 1
    except BaseException:  # noqa: BLE001 - report any failure of the profiled program
        traceback.print_exc()
        exit_code = 1
    elapsed = time.perf_counter() - start
    try:
        sys.stdout.flush()
        sys.stderr.flush()
    except Exception:  # noqa: BLE001
        pass

    stats = pstats.Stats(profiler)
    total_time = 0.0
    total_calls = 0
    out = real_stdout
    for (file, line, name), (cc, nc, tt, ct, callers) in stats.stats.items():
        total_time += tt
        total_calls += nc
        callers_list = []
        for (cfile, cline, cname), value in callers.items():
            # pstats stores either an int (call count) or a (cc, nc, tt, ct) tuple.
            if isinstance(value, tuple):
                ccc, cnc, ctt, cct = value
            else:
                ccc = cnc = int(value)
                ctt = cct = 0.0
            callers_list.append({"file": cfile, "line": cline, "name": cname, "ncalls": cnc, "primitive_calls": ccc, "tottime": ctt, "cumtime": cct})
        _emit({"file": file, "line": line, "name": name, "ncalls": nc, "primitive_calls": cc, "tottime": tt, "cumtime": ct, "callers": callers_list}, out)
    _emit({"event": "summary", "total_time": total_time, "total_calls": total_calls, "elapsed": elapsed, "exit_code": exit_code, "functions": len(stats.stats)}, out)
    out.flush()
    return exit_code


if __name__ == "__main__":
    sys.exit(main())
