#!/usr/bin/env bash
# Builds the unixODBC driver manager that RustPHP.app bundles (run on macOS).
#
# Usage: packaging/macos/build-unixodbc.sh [--universal] [--prefix DIR]
#   --universal  arm64 + x86_64 libraries merged with lipo (default: this machine's arch)
#   --prefix DIR output directory (default: <target dir>/macos-unixodbc)
#
# macOS ships no ODBC driver manager, and the database backend links libodbc. A release
# binary linked against Homebrew's copy only starts on Macs that have Homebrew's unixodbc
# at the same path, and Homebrew has one architecture per machine. This script builds the
# pinned unixODBC source (the same archive as the Flatpak manifest) with its own libltdl,
# so that DIR/lib/libodbc.2.dylib has no dependency outside macOS.
#
# Output: DIR/lib (libodbc*.dylib; add it to LIBRARY_PATH for cargo and pass
# RUSTPHP_MACOS_DYLIB_DIR=DIR to build-app.sh), DIR/include, DIR/licenses (LGPL text and
# the source reference, copied into the bundle).
#
# Driver and data-source configuration is read from Homebrew's location for the running
# architecture (/opt/homebrew/etc on Apple Silicon, /usr/local/etc on Intel), where
# Homebrew's ODBC drivers register themselves; ODBCSYSINI / ODBCINI override it.
set -euo pipefail

VERSION=2.3.12
URL="https://www.unixodbc.org/unixODBC-$VERSION.tar.gz"
SHA256=f210501445ce21bf607ba51ef8c125e10e22dffdffec377646462df5f01915ec
MIN_MACOS=11.0

die() { echo "build-unixodbc: $*" >&2; exit 1; }
UNIVERSAL=0
PREFIX=""
while (($#)); do
  case "$1" in
    --universal) UNIVERSAL=1 ;;
    --prefix) (($# >= 2)) || die "--prefix needs a directory"; PREFIX="$2"; shift ;;
    -h|--help) sed -n '2,/^set -euo pipefail$/{/^set /d;s/^# \{0,1\}//;p;}' "$0"; exit 0 ;;
    *) die "unknown option: $1" ;;
  esac
  shift
done
[[ $(uname -s) == Darwin ]] || die "run on macOS"
ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)"
PREFIX="${PREFIX:-${CARGO_TARGET_DIR:-$ROOT/target}/macos-unixodbc}"
mkdir -p "$PREFIX"
PREFIX="$(cd "$PREFIX" && pwd)"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/rustphp-unixodbc.XXXXXX")"
trap 'rm -rf -- "$WORK"' EXIT

curl -fsSL --retry 3 -o "$WORK/unixODBC.tar.gz" "$URL"
echo "$SHA256  $WORK/unixODBC.tar.gz" | shasum -a 256 -c - >/dev/null || die "checksum mismatch for $URL"

if ((UNIVERSAL)); then ARCHS=(arm64 x86_64); else ARCHS=("$(uname -m)"); fi
for arch in "${ARCHS[@]}"; do
  case "$arch" in
    arm64) host=aarch64-apple-darwin; etc=/opt/homebrew/etc ;;
    x86_64) host=x86_64-apple-darwin; etc=/usr/local/etc ;;
    *) die "unsupported architecture: $arch" ;;
  esac
  mkdir -p "$WORK/$arch"
  tar -xzf "$WORK/unixODBC.tar.gz" -C "$WORK/$arch" --strip-components 1
  (
    cd "$WORK/$arch"
    export MACOSX_DEPLOYMENT_TARGET=$MIN_MACOS
    ./configure --quiet --host="$host" --prefix="$WORK/out-$arch" --sysconfdir="$etc" \
      --disable-static --enable-gui=no --with-included-ltdl --disable-dependency-tracking \
      CC="clang -arch $arch" CFLAGS="-O2 -mmacosx-version-min=$MIN_MACOS" \
      LDFLAGS="-mmacosx-version-min=$MIN_MACOS"
    make -s -j"$(sysctl -n hw.ncpu)" >/dev/null
    make -s install >/dev/null
  )
done

rm -rf -- "$PREFIX/lib" "$PREFIX/include" "$PREFIX/licenses"
mkdir -p "$PREFIX/lib" "$PREFIX/licenses"
first="$WORK/out-${ARCHS[0]}"
cp -R "$first/include" "$PREFIX/include"
for lib in "$first"/lib/*.dylib; do
  name="$(basename "$lib")"
  if [[ -L $lib ]]; then
    ln -sf "$(readlink "$lib")" "$PREFIX/lib/$name"
  elif ((UNIVERSAL)); then
    lipo -create -output "$PREFIX/lib/$name" "$WORK/out-arm64/lib/$name" "$WORK/out-x86_64/lib/$name"
  else
    cp "$lib" "$PREFIX/lib/$name"
  fi
done
cp "$WORK/${ARCHS[0]}/COPYING" "$PREFIX/licenses/unixODBC-$VERSION-COPYING.txt"
cat > "$PREFIX/licenses/unixODBC-$VERSION-SOURCE.txt" <<NOTE
RustPHP.app bundles the unixODBC $VERSION driver manager (Contents/Frameworks/libodbc*.dylib)
as unmodified shared libraries under the GNU Lesser General Public License 2.1
(unixODBC-$VERSION-COPYING.txt). Source: $URL
(SHA256 $SHA256), built by packaging/macos/build-unixodbc.sh.
You may replace the libraries in Contents/Frameworks with your own build.
NOTE
echo "unixODBC $VERSION (${ARCHS[*]}): $PREFIX"
for lib in "$PREFIX"/lib/libodbc.2.dylib; do
  echo "  $(basename "$lib"): $(lipo -archs "$lib")"
  otool -L "$lib" | sed 's/^/    /'
done
