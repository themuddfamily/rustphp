#!/usr/bin/env bash
# Runs the IDE headlessly on a virtual X display (never shows a window on the
# user's desktop) and captures a screenshot. Usage:
#   scripts/smoke.sh <project-dir> --open-file f.py --screenshot out.png [--run] [--tool git] [--terminal "cmd"]
#   [--input-script steps.txt]   replay mouse/keyboard input (see crates/rustphp-ui/src/input_script.rs:
#                                wait/move/click/dclick/down/up/drag/key/type/paste, coordinates in px)
#   RUSTPHP_SMOKE_DELAY=<s>       seconds before the screenshot is taken
#   RUSTPHP_SMOKE_UNTRUSTED=1     do not trust every project (exercise the trust dialog / safe mode)
#   RUSTPHP_SMOKE_PROFILE=release run ./target/release/rustphp instead of ./target/debug/rustphp
#   RUSTPHP_SMOKE_TIMEOUT=<s>     hard timeout of the IDE process (default 120)
#   RUSTPHP_SMOKE_AWAIT_SCRIPT=1  take the screenshot only after the input script finished
#   RUSTPHP_SMOKE_DEADLINE=<s>    latest screenshot time (default max(20, delay + 15))
#   RUSTPHP_SMOKE_RENDERER=gpu    render on the hardware GPU instead of llvmpipe (default software).
#                                 Still the private Xvfb (frames are copied into it); on WSL2
#                                 (/dev/dxg) Mesa's d3d12 driver is selected unless GALLIUM_DRIVER
#                                 is set. The IDE's performance trace records the actual renderer.
set -euo pipefail
cd "$(dirname "$0")/.."
export WAYLAND_DISPLAY=
unset WAYLAND_DISPLAY
export WINIT_UNIX_BACKEND=x11
case "${RUSTPHP_SMOKE_RENDERER:-software}" in
    software)
        unset GALLIUM_DRIVER
        export LIBGL_ALWAYS_SOFTWARE=1 ;;
    gpu)
        unset LIBGL_ALWAYS_SOFTWARE
        if [ -z "${GALLIUM_DRIVER:-}" ] && [ -e /dev/dxg ]; then
            export GALLIUM_DRIVER=d3d12
        fi ;;
    *) echo "RUSTPHP_SMOKE_RENDERER must be software or gpu" >&2; exit 2 ;;
esac
# Default configuration directory: inside the shared RustPHP work root when it
# exists (no new top-level folder in /tmp), otherwise in the user's cache.
if [ -z "${RUSTPHP_CONFIG_DIR:-}" ]; then
    if [ -d /tmp/rustpy-work ]; then
        RUSTPHP_CONFIG_DIR=/tmp/rustpy-work/tmp/rustphp-smoke-config
    else
        RUSTPHP_CONFIG_DIR="${XDG_CACHE_HOME:-$HOME/.cache}/rustphp-smoke-config"
    fi
fi
mkdir -p "$RUSTPHP_CONFIG_DIR"
export RUSTPHP_CONFIG_DIR
if [ -z "${RUSTPHP_SMOKE_UNTRUSTED:-}" ]; then
    export RUSTPHP_TRUST_ALL=1
else
    unset RUSTPHP_TRUST_ALL
fi
case "${RUSTPHP_SMOKE_PROFILE:-debug}" in
    debug|release) profile="${RUSTPHP_SMOKE_PROFILE:-debug}" ;;
    *) echo "RUSTPHP_SMOKE_PROFILE must be debug or release" >&2; exit 2 ;;
esac
timeout="${RUSTPHP_SMOKE_TIMEOUT:-120}"
case "$timeout" in
    ''|*[!0-9]*) echo "RUSTPHP_SMOKE_TIMEOUT must be whole seconds" >&2; exit 2 ;;
esac
exec xvfb-run -a -s "-screen 0 1400x900x24" timeout "$timeout" "./target/$profile/rustphp" "$@"
