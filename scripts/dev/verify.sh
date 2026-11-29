#!/usr/bin/env bash
# Verification for both feature configurations with capped resources.
#
#   scripts/dev/verify.sh [php|python|all] [--full]
#
# php     (the default: every crate's default features are PHP-only, so plain
#         `cargo test --workspace` is this configuration): fmt, strict clippy on
#         all targets, and every workspace test.
# python  (opt-in `--features <crate>/python`, the RustPy-compatible library graph):
#         strict clippy on all targets (type-checks every test and example
#         without linking executables), then the unit tests (`--lib`) of every
#         crate with python enabled. --full adds the integration tests, a second
#         copy of the largest test executables.
#         Both select the whole workspace: Cargo unifies third-party features
#         over the selected packages only, so a `-p` subset compiled its own
#         copy of ~400 dependencies; with `--workspace` the python run reuses the
#         php run's dependencies and the crates python does not change.
# all     php, then python.
#
# Resources (AGENTS.md: shared PC): VERIFY_CORES (default 2) caps cores, Cargo
# jobs, Rayon workers and test threads; the process runs at nice 10 and with
# CPU affinity so children inherit the cap. CARGO_TARGET_DIR is honoured.
set -euo pipefail
cd "$(dirname "$0")/../.."

mode="${1:-php}"
full=0
for arg in "$@"; do [ "$arg" = "--full" ] && full=1; done

cores="${VERIFY_CORES:-2}"
export CARGO_BUILD_JOBS="$cores" RAYON_NUM_THREADS="$cores" RUST_TEST_THREADS="$cores"
export CARGO_INCREMENTAL=0
last_core=$(( cores - 1 ))
run() {
    echo "+ $*" >&2
    nice -n 10 taskset -c "0-$last_core" "$@"
}

# Crates whose own code has python-gated parts (a `python` feature).
python_crates() {
    for manifest in crates/*/Cargo.toml; do
        if grep -qE '^python *=' "$manifest"; then
            basename "$(dirname "$manifest")"
        fi
    done
}
# VERIFY_NO_RUN=1 builds the test executables without running them (footprint measurements).
no_run=()
[ "${VERIFY_NO_RUN:-0}" = 1 ] && no_run=(--no-run)

verify_php() {
    run cargo fmt --all -- --check
    run cargo clippy --locked --workspace --all-targets -- -D warnings
    run cargo test --locked --workspace "${no_run[@]}"
}

verify_python() {
    local all=()
    for c in $(python_crates); do all+=("$c/python"); done
    local IFS=,
    run cargo clippy --locked --workspace --all-targets --features "${all[*]}" -- -D warnings
    # The CPython AST oracle example needs serde_json's arbitrary_precision, which would
    # change serde_json (and everything above it) for the whole graph: checked on its own.
    run cargo clippy --locked -p rustphp-syntax --features cpython-oracle --example cpython_oracle -- -D warnings
    if [ "$full" = 1 ]; then
        run cargo test --locked --workspace --features "${all[*]}" "${no_run[@]}"
    else
        run cargo test --locked --workspace --features "${all[*]}" --lib "${no_run[@]}"
    fi
}

case "$mode" in
    php) verify_php ;;
    python) verify_python ;;
    all) verify_php; verify_python ;;
    *) echo "usage: $0 [php|python|all] [--full]" >&2; exit 2 ;;
esac
