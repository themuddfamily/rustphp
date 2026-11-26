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
#         without linking executables), then the unit tests of the library
#         crates that contain python-gated code. --full adds their
#         integration tests and the UI/CLI/LSP/binary crates, which is a
#         second copy of the largest test executables (tens of GB).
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
# Python tests of these link the whole UI stack: only with --full.
heavy='^(rustphp|rustphp-ui|rustphp-cli|rustphp-lsp)$'

verify_php() {
    run cargo fmt --all -- --check
    run cargo clippy --locked --workspace --all-targets -- -D warnings
    run cargo test --locked --workspace
}

verify_python() {
    local all=()
    for c in $(python_crates); do all+=("$c/python"); done
    (
        IFS=,
        run cargo clippy --locked --workspace --all-targets --features "${all[*]}" -- -D warnings
    )
    local pkgs=() feats=()
    for c in $(python_crates); do
        if [ "$full" = 0 ] && [[ "$c" =~ $heavy ]]; then
            continue
        fi
        pkgs+=(-p "$c")
        feats+=("$c/python")
    done
    local IFS=,
    if [ "$full" = 1 ]; then
        run cargo test --locked --no-default-features --features "${feats[*]}" "${pkgs[@]}"
    else
        run cargo test --locked --no-default-features --features "${feats[*]}" "${pkgs[@]}" --lib
    fi
}

case "$mode" in
    php) verify_php ;;
    python) verify_python ;;
    all) verify_php; verify_python ;;
    *) echo "usage: $0 [php|python|all] [--full]" >&2; exit 2 ;;
esac
