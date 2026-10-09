#!/usr/bin/env bash
# Runs the IDE headlessly on a virtual X display (never shows a window on the
# user's desktop) and captures a screenshot. Usage:
#   scripts/smoke.sh <project-dir> --open-file f.py --screenshot out.png [--run] [--tool git] [--terminal "cmd"]
set -euo pipefail
cd "$(dirname "$0")/.."
export WAYLAND_DISPLAY=
unset WAYLAND_DISPLAY
export WINIT_UNIX_BACKEND=x11
export LIBGL_ALWAYS_SOFTWARE=1
export RUSTPY_CONFIG_DIR="${RUSTPY_CONFIG_DIR:-/tmp/rustpy-smoke-config}"
export RUSTPY_TRUST_ALL=1
exec xvfb-run -a -s "-screen 0 1400x900x24" timeout 120 ./target/debug/rustpy "$@"
