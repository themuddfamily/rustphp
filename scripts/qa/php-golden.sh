#!/usr/bin/env bash
# Every child (including Cargo, tests and optional corpus setup) inherits caps.
set -euo pipefail
repo_root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)
if [[ "$(uname -s)" != Linux ]]; then
    echo 'PHP golden CI requires Linux CPU affinity (taskset).' >&2
    exit 2
fi
command -v taskset >/dev/null
command -v nice >/dev/null
# Reuse an existing RustPHP root; never allocate another top-level /tmp folder.
validation_root=${RUSTPHP_TMP_ROOT:-/tmp/rustpy-work}
if [[ ! -d "$validation_root" ]]; then
    echo 'Set RUSTPHP_TMP_ROOT to an existing RustPHP temporary root.' >&2
    exit 2
fi
mkdir -p -- "$validation_root/php-golden-tmp"
export TMPDIR="$validation_root/php-golden-tmp"
export CARGO_BUILD_JOBS=2 RAYON_NUM_THREADS=2 RUST_TEST_THREADS=2
# Keep the existing shared Cargo cache; do not create a target per corpus.
shared_git_dir=$(git -C "$repo_root" rev-parse --path-format=absolute --git-common-dir)
shared_repo_root=$(cd -- "$shared_git_dir/.." && pwd)
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-"$shared_repo_root/target"}
validation_cpus=$(python3 -c 'import os; print(",".join(map(str, sorted(os.sched_getaffinity(0))[:2])))')
cd -- "$repo_root"
exec taskset -c "$validation_cpus" nice -n 10 python3 scripts/qa/php_golden_ci.py "$@"
