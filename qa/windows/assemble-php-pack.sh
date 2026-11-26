#!/usr/bin/env bash
# Source preparation is independent of execution. Run at final verification.
# The caller supplies the shared Cargo lock, two-core affinity and nice level.
set -euo pipefail
cd "$(dirname "$0")/../.."
out="${1:?usage: assemble-php-pack.sh <output directory>}"
# Refuse stale payloads before any build: acceptance hashes must identify only
# this assembly, not unrelated executables left by an older pack.
if [[ -e "$out" && ! -d "$out" ]]; then
    echo "Output is not a directory: $out" >&2
    exit 2
fi
if [[ -d "$out" && -n "$(find "$out" -mindepth 1 -maxdepth 1 -print -quit)" ]]; then
    echo "Output directory must be empty: $out" >&2
    exit 2
fi
target_dir="${CARGO_TARGET_DIR:-$PWD/target}"
export CARGO_TARGET_DIR="$target_dir"
export CARGO_BUILD_JOBS=2 RAYON_NUM_THREADS=2 RUST_TEST_THREADS=2
scripts/build-windows.sh
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc
export CC_x86_64_pc_windows_gnu=x86_64-w64-mingw32-gcc
export AR_x86_64_pc_windows_gnu=x86_64-w64-mingw32-ar
cargo build --locked --release --no-default-features -j2 \
    --target x86_64-pc-windows-gnu -p rustphp-project --features dev-examples --example windows_php_acceptance
mkdir -p "$out"
# build-windows.sh leaves unrelated staging files alone; never package them.
cp "$target_dir/windows-portable/rustphp.exe" \
    "$target_dir/windows-portable/THIRD-PARTY-NOTICES.txt" "$out/"
for dll in libgcc_s_seh-1.dll libstdc++-6.dll libwinpthread-1.dll; do
    if [[ -f "$target_dir/windows-portable/$dll" ]]; then
        cp "$target_dir/windows-portable/$dll" "$out/"
    fi
done
cp "$target_dir/x86_64-pc-windows-gnu/release/examples/windows_php_acceptance.exe" "$out/"
cp qa/windows/run-php-acceptance.ps1 qa/windows/check-native-icon.ps1 qa/windows/README.md "$out/"
{
    echo "commit: $(git rev-parse HEAD)"
    echo "built: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
    echo 'target: x86_64-pc-windows-gnu; release; PHP-only'
} > "$out/pack-info.txt"
(cd "$out" && shopt -s nullglob && sha256sum -- *.exe *.dll *.ps1 *.txt README.md > SHA256SUMS)
