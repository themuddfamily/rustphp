#!/usr/bin/env bash
# Builds a Debian/Ubuntu package with cargo-deb (https://github.com/kornelski/cargo-deb)
# from the [package.metadata.deb] section of crates/rustphp/Cargo.toml:
#   /usr/bin/rustphp and /usr/bin/pstorm (the common `pstorm` launcher name)
#   /usr/share/applications/rustphp.desktop
#   /usr/share/icons/hicolor/scalable/apps/rustphp.svg and <N>x<N>/apps/rustphp.png
# Depends: libgtk-3-0 | libxkbcommon0 and libodbc2, plus dpkg-shlibdeps ($auto).
#
# Usage: packaging/linux/build-deb.sh [cargo-deb options...]
#   e.g. --no-build (package the existing target/release/rustphp),
#        --target aarch64-unknown-linux-gnu, --deb-revision 2, -o DIR
#   (`cargo deb --help` lists them all). The script adds --locked and --strip (the
#   release profile keeps debug info, which cargo-deb would otherwise ship) unless
#   given --locked, --strip, --no-strip, --separate-debug-symbols or --dbgsym.
#
# Requires cargo-deb (installed with `cargo install cargo-deb --locked` when missing)
# and dpkg-dev, whose dpkg-shlibdeps computes the $auto library dependencies.
# Source builds also need unixodbc-dev; libodbc2 supplies the installed runtime.
# Output: target/debian/rustphp_<version>-1_<arch>.deb (the path is printed at the end).
set -euo pipefail

usage() { sed -n '2,/^set -euo pipefail$/{/^set /d;s/^# \{0,1\}//;p;}' "$0"; }

ARGS=(-p rustphp --features "${RUSTPHP_RELEASE_FEATURES-native-web-preview}")
add_locked=1
add_strip=1
for arg in "$@"; do
  case "$arg" in
    -h|--help) usage; exit 0 ;;
    --locked) add_locked=0 ;;
    --strip|--no-strip|--separate-debug-symbols|--dbgsym) add_strip=0 ;;
  esac
done
if ((add_locked)); then ARGS+=(--locked); fi
if ((add_strip)); then ARGS+=(--strip); fi

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT"
# crates/rustphp/Cargo.toml installs packaging/generated/THIRD-PARTY-NOTICES.txt: the tracked
# notices plus the licence files shipped inside the PHP stubs archive.
python3 packaging/update-notices.py --packaged >/dev/null

if ! cargo deb --version >/dev/null 2>&1; then
  echo "build-deb: cargo-deb not found; installing it with 'cargo install cargo-deb --locked'" >&2
  cargo install cargo-deb --locked
fi
if ! command -v dpkg-shlibdeps >/dev/null 2>&1; then
  echo "build-deb: warning: dpkg-shlibdeps (package dpkg-dev) is missing; the \$auto library dependencies will be left out" >&2
fi

# cargo-deb runs `cargo build --release -p rustphp` itself unless --no-build is given
# and prints the path of the package as the last line on stdout.
DEB="$(cargo deb "${ARGS[@]}" "$@" | tail -n 1)"
if [[ ! -f $DEB ]]; then
  echo "build-deb: cargo-deb did not report a package path (got: '$DEB')" >&2
  exit 1
fi
echo "Debian package: $DEB"
# A cross build (e.g. --target aarch64-unknown-linux-gnu on an x86_64 host) without the
# target architecture's libraries installed (dpkg --add-architecture arm64 plus the
# libgtk-3-dev:arm64 ... packages) leaves dpkg-shlibdeps unable to resolve $auto. cargo-deb
# then writes a package without libc6, WebKitGTK or OpenSSL dependencies, which installs
# but cannot start. Refuse it unless RUSTPHP_DEB_ALLOW_INCOMPLETE_DEPENDS=1.
if command -v dpkg-deb >/dev/null 2>&1 && [[ ${RUSTPHP_DEB_ALLOW_INCOMPLETE_DEPENDS:-0} != 1 ]]; then
  if ! dpkg-deb --field "$DEB" Depends | grep -q 'libc6'; then
    echo "build-deb: $DEB has no automatic (dpkg-shlibdeps) library dependencies:" >&2
    echo "  Depends: $(dpkg-deb --field "$DEB" Depends)" >&2
    echo "build-deb: install the target architecture's libraries or build on a native host" >&2
    echo "build-deb: (RUSTPHP_DEB_ALLOW_INCOMPLETE_DEPENDS=1 keeps the package anyway)" >&2
    rm -f -- "$DEB"
    exit 1
  fi
fi
if command -v dpkg-deb >/dev/null 2>&1; then
  dpkg-deb --field "$DEB" Package Version Architecture Depends Recommends
  dpkg-deb --contents "$DEB" | awk '$NF !~ /\/$/ { print "  " $NF }'
fi
