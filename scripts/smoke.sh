#!/usr/bin/env bash
# Runs the IDE headlessly on a virtual X display (never shows a window on the
# user's desktop) and captures a screenshot. Usage:
#   scripts/smoke.sh <project-dir> --open-file f.py --screenshot out.png [--run] [--tool git] [--terminal "cmd"]
#   [--input-script steps.txt]   replay mouse/keyboard input (see crates/rustpy-ui/src/input_script.rs:
#                                wait/move/click/dclick/down/up/drag/key/type/paste, coordinates in px)
#   RUSTPY_SMOKE_DELAY=<s>       seconds before the screenshot is taken
#   RUSTPY_SMOKE_UNTRUSTED=1     do not trust every project (exercise the trust dialog / safe mode)
set -euo pipefail
cd "$(dirname "$0")/.."
export WAYLAND_DISPLAY=
unset WAYLAND_DISPLAY
export WINIT_UNIX_BACKEND=x11
export LIBGL_ALWAYS_SOFTWARE=1
export RUSTPY_CONFIG_DIR="${RUSTPY_CONFIG_DIR:-/tmp/rustpy-smoke-config}"
if [ -z "${RUSTPY_SMOKE_UNTRUSTED:-}" ]; then
    export RUSTPY_TRUST_ALL=1
else
    unset RUSTPY_TRUST_ALL
fi
exec xvfb-run -a -s "-screen 0 1400x900x24" timeout 120 ./target/debug/rustpy "$@"
