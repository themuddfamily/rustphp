#!/usr/bin/env bash
# Capture real native PHP documentation UI; review the resulting screenshots.
# Usage: nice -n 10 taskset -c 0,1 env TMPDIR=/tmp/rustphp-final/tmp \
#   bash scripts/qa/php-docs-gui.sh /absolute/path/to/rustphp /absolute/output/dir
set -euo pipefail
binary="$(realpath "${1:?provide an existing RustPHP binary}")"
out="$(realpath -m "${2:?provide an output directory}")"
mkdir -p "$out" "${TMPDIR:?set TMPDIR inside the shared RustPHP root}"
export CARGO_BUILD_JOBS=2 RAYON_NUM_THREADS=2 RUST_TEST_THREADS=2
mkdir "$out/project" "$out/bin"
printf '%s\n' '{"require":{"ext-apcu":"*"}}' > "$out/project/composer.json"
export RUSTPHP_SYSTEM_DIR="$out/system" RUSTPHP_LOG_DIR="$out/log"
export LP_NUM_THREADS=2
# Both desktop opener paths are intercepted: no real browser is started.
cat > "$out/bin/xdg-open" <<'OPEN'
#!/bin/sh
printf '%s\n' "$@" >> "$RUSTPHP_DOC_URL_LOG"
OPEN
chmod +x "$out/bin/xdg-open"
export PATH="$out/bin:$PATH" BROWSER="$out/bin/xdg-open"
export RUSTPHP_DOC_URL_LOG="$out/external-urls.txt"
: > "$RUSTPHP_DOC_URL_LOG"
export RUSTPHP_TRUST_ALL=1 WINIT_UNIX_BACKEND=x11 LIBGL_ALWAYS_SOFTWARE=1
unset WAYLAND_DISPLAY
export RUSTPHP_SMOKE_AWAIT_SCRIPT=1 RUSTPHP_SMOKE_DELAY=1 RUSTPHP_SMOKE_DEADLINE=45
capture() {
    local name="$1" symbol="$2" external="$3"
    printf '<?php\n%s("documentation probe");\n' "$symbol" > "$out/project/$name.php"
    cat > "$out/$name.steps" <<'STEPS'
wait 8
key Home ctrl
key ArrowDown
key Home
key ArrowRight
key ArrowRight
key Q ctrl
wait 3
STEPS
    if [ "$external" = yes ]; then
        cat >> "$out/$name.steps" <<'STEPS'
key Escape
key F1 shift
wait 3
STEPS
    fi
    export RUSTPHP_CONFIG_DIR="$out/config-$name"
    xvfb-run -a -s '-screen 0 1400x900x24' timeout 65 "$binary" --new-window \
        "$out/project" --open-file "$out/project/$name.php" \
        --input-script "$out/$name.steps" --screenshot "$out/$name.png" \
        > "$out/$name.log" 2>&1
    test -s "$out/$name.png"
}
capture bundled strlen no
capture version str_contains no
capture overload apcu_add no
capture external strlen yes
# This assertion proves the external action reached the URL opener, without a browser.
if [[ "$(cat "$RUSTPHP_DOC_URL_LOG")" != "https://www.php.net/manual/en/function.strlen.php" ]]; then
    echo 'External docs URL was not captured; inspect external.log and external.png.' >&2
    exit 1
fi
cat > "$out/REVIEW.txt" <<'REVIEW'
Execution captures are not automatic visual acceptance.
Review bundled.png: Ctrl+Q should show native strlen documentation and PHP manual link.
Review version.png: str_contains documentation should include its PHP availability boundary.
Review external.png and external-urls.txt: Shift+F1 should reach the strlen manual URL.
Reject welcome/trust/settings screens or an empty/missing documentation popup.
Review overload.png for the alternate array signature of apcu_add under Overloads.
REVIEW
printf 'Captures ready for visual review: %s\n' "$out"
