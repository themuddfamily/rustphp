#!/usr/bin/env bash
# Archive layout is the updater contract: rustphp is a top-level regular executable.
# Libraries are not bundled. The host must provide libodbc.so.2 (Debian/Ubuntu
# libodbc2) for the mandatory database backend; builds require unixodbc-dev.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$root"
target="${1:-$(rustc -vV | sed -n 's/^host: //p')}"
case "$target" in x86_64-unknown-linux-gnu) arch=x86_64;; aarch64-unknown-linux-gnu) arch=aarch64;; *) echo 'unsupported Linux target' >&2; exit 2;; esac
version="$(awk -F'"' '/^\[/ {s=$0} s=="[workspace.package]" && /^version/ {print $2;exit}' Cargo.toml)"
base="${CARGO_TARGET_DIR:-$root/target}"
out="${RUSTPHP_DIST_DIR:-$base/dist}"
mkdir -p "$out"
if [[ ${RUSTPHP_NO_BUILD:-0} != 1 ]]; then
  cargo build --locked --release -p rustphp --target "$target" --features "${RUSTPHP_RELEASE_FEATURES-native-web-preview}"
fi
stage="$(mktemp -d "$out/archive.XXXXXX")"
trap 'rm -rf "$stage"' EXIT
install -m755 "$base/$target/release/rustphp" "$stage/rustphp"
# The release profile keeps line-level debug info (debug = 1, ~850 MB); ship the binary
# without it, as the other packages do. RUSTPHP_NO_STRIP=1 keeps it.
if [[ ${RUSTPHP_NO_STRIP:-0} != 1 ]]; then
  strip_tool="strip"
  [[ $(uname -m) == "$arch" ]] || strip_tool="$arch-linux-gnu-strip"
  if command -v "$strip_tool" >/dev/null 2>&1; then
    "$strip_tool" --strip-debug "$stage/rustphp"
  else
    echo "build-tar: note: $strip_tool not found; the binary keeps its debug info" >&2
  fi
fi
# The packaged notices add the licence files shipped inside the PHP stubs archive.
python3 packaging/update-notices.py --packaged "$stage/THIRD-PARTY-NOTICES.txt" >/dev/null
chmod 644 "$stage/THIRD-PARTY-NOTICES.txt"
install -m644 packaging/linux/rustphp.desktop packaging/linux/rustphp.svg packaging/linux/rustphp-mime.xml "$stage/"
cp -R packaging/linux/icons "$stage/icons"
# pstorm: the common PHP-IDE launcher name, next to rustphp (the system packages' /usr/bin/pstorm
# runs rustphp from the PATH; this one runs the binary beside it).
printf '%s\n' '#!/bin/sh' 'exec "$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)/rustphp" "$@"' > "$stage/pstorm"
chmod 755 "$stage/pstorm"
tar -C "$stage" -czf "$out/rustphp-$version-linux-$arch.tar.gz" rustphp pstorm rustphp.desktop rustphp.svg icons rustphp-mime.xml THIRD-PARTY-NOTICES.txt
