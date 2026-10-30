#!/usr/bin/env bash
# Source preparation is independent of execution. Run at final verification.
# The caller supplies the shared Cargo lock, two-core affinity and nice level.
set -euo pipefail
cd "$(dirname "$0")/../.."
out="${1:?usage: assemble-php-pack.sh <output directory>}"
target_dir="${CARGO_TARGET_DIR:-$PWD/target}"
export CARGO_TARGET_DIR="$target_dir"
export CARGO_BUILD_JOBS=2 RAYON_NUM_THREADS=2 RUST_TEST_THREADS=2
scripts/build-windows.sh
cargo build --locked --release --no-default-features -j2 \
    --target x86_64-pc-windows-gnu -p rustphp-project --example windows_php_acceptance
mkdir -p "$out"
cp "$target_dir/windows-portable/"* "$out/"
cp "$target_dir/x86_64-pc-windows-gnu/release/examples/windows_php_acceptance.exe" "$out/"
cp qa/windows/run-php-acceptance.ps1 qa/windows/check-native-icon.ps1 "$out/"
{
    echo "commit: $(git rev-parse HEAD)"
    echo "built: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
    echo 'target: x86_64-pc-windows-gnu; release; PHP-only'
} > "$out/pack-info.txt"
(cd "$out" && shopt -s nullglob && sha256sum -- *.exe *.dll *.ps1 pack-info.txt > SHA256SUMS)
