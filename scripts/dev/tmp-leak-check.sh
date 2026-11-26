#!/usr/bin/env bash
# Runs a crate's tests with an isolated, empty TMPDIR and reports what they
# leave behind (temporary directories that outlived their test).
#
#   scripts/dev/tmp-leak-check.sh <crate> [test name filter...]
#
# Builds the test executables first (CARGO, default `cargo`; on the shared
# RustPHP PC use CARGO=/tmp/rustpy-work/cargo.sh), then runs each executable
# directly with TMPDIR pointing at a fresh directory, so the build itself never
# writes there (LEAK_CARGO_ARGS adds cargo options, e.g. "--features python").
# After the run it waits LEAK_SETTLE seconds (default 3) for
# detached threads, then lists every leftover top-level entry with its size.
# Exit status 1 when anything is left (other than the shared caches named in
# LEAK_ALLOW, default `rustphp-php-stubs`). The isolated directory is created under
# LEAK_ROOT (default: $TMPDIR or /tmp) and removed afterwards unless
# LEAK_KEEP=1.
set -euo pipefail
cd "$(dirname "$0")/../.."

crate="${1:?usage: $0 <crate> [test filter...]}"
shift
cargo_cmd="${CARGO:-cargo}"
settle="${LEAK_SETTLE:-3}"
root="${LEAK_ROOT:-${TMPDIR:-/tmp}}"

mapfile -t executables < <(
    # shellcheck disable=SC2086 # LEAK_CARGO_ARGS is a list of cargo options.
    $cargo_cmd test -p "$crate" ${LEAK_CARGO_ARGS:-} --no-run --message-format=json 2>/dev/null \
        | python3 -c '
import json, sys
for line in sys.stdin:
    try:
        message = json.loads(line)
    except ValueError:
        continue
    if message.get("reason") == "compiler-artifact" and message.get("profile", {}).get("test") and message.get("executable"):
        print(message["executable"])
'
)
if [ "${#executables[@]}" -eq 0 ]; then
    echo "tmp-leak-check: no test executables for $crate (build failed?)" >&2
    exit 2
fi

isolated="$(mktemp -d "$root/leak-check.XXXXXX")"
cleanup() { [ "${LEAK_KEEP:-0}" = 1 ] || rm -rf "$isolated"; }
trap cleanup EXIT

status=0
manifest_dir="crates/$crate"
for executable in "${executables[@]}"; do
    echo "+ TMPDIR=$isolated $(basename "$executable") $*" >&2
    # Integration and unit tests run from the crate directory, as under cargo.
    if ! (cd "$manifest_dir" && TMPDIR="$isolated" "$executable" "$@" >/dev/null); then
        echo "tmp-leak-check: $(basename "$executable") failed" >&2
        status=3
    fi
done
sleep "$settle"

# Known shared caches: one fixed directory reused by every run (stubs unpacked
# once per stubs commit), not a per-test leak. LEAK_ALLOW overrides the list.
# behat_gherkin_cache / behat_rerun_cache: Behat's own fixed-name caches in
# sys_get_temp_dir() (real-Behat UI tests run the tool with the inherited TMPDIR).
allow="${LEAK_ALLOW-rustphp-php-stubs behat_gherkin_cache behat_rerun_cache}"
mapfile -t leftovers < <(
    find "$isolated" -mindepth 1 -maxdepth 1 | sort | while read -r entry; do
        name=$(basename "$entry")
        for allowed in $allow; do
            if [ "$name" = "$allowed" ]; then
                echo "tmp-leak-check: shared cache $name (allowed)" >&2
                continue 2
            fi
        done
        echo "$entry"
    done
)
if [ "${#leftovers[@]}" -eq 0 ]; then
    echo "tmp-leak-check: $crate left nothing in TMPDIR"
    exit "$status"
fi
echo "tmp-leak-check: $crate left ${#leftovers[@]} entries in TMPDIR:"
for entry in "${leftovers[@]}"; do
    size=$( (du -sh "$entry" 2>/dev/null || true) | cut -f1)
    inner=$( (find "$entry" -mindepth 1 -maxdepth 3 2>/dev/null || true) | sed "s|^$entry/||" | head -4 | tr '\n' ' ' || true)
    echo "  $(basename "$entry")  $size  $inner"
done
exit 1
