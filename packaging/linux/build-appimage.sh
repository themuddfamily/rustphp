#!/usr/bin/env bash
# Builds RustPy-<version>-<arch>.AppImage from target/release/rustpy.
#
# Usage: packaging/linux/build-appimage.sh [--no-build] [--no-strip] [--out DIR]
#   --no-build  package the existing release binary instead of running
#               `cargo build --locked --release -p rustpy` first
#   --no-strip  keep the debug info (the release profile has debug = 1)
#   --out DIR   output directory (default: <target dir>/appimage)
#
# Steps: build -> assemble DIR/RustPy.AppDir (AppRun, rustpy.desktop, rustpy.svg,
# .DirIcon, usr/bin/rustpy, usr/share/applications, usr/share/icons) -> find
# appimagetool ($APPIMAGETOOL, then PATH, then a copy downloaded once into DIR)
# -> DIR/RustPy-<version>-<arch>.AppImage for the host architecture.
#
# Environment:
#   CARGO_TARGET_DIR  where cargo puts the binary (default: target)
#   APPIMAGETOOL      appimagetool executable to use (skips the lookup and download)
#   APPIMAGETOOL_URL  download URL (default: the "continuous" GitHub release)
#
# No libraries are bundled: the AppImage needs a glibc at least as new as the build
# machine's and the host's X11/Wayland, xkbcommon and EGL/GL libraries (loaded at run time).
set -euo pipefail

usage() { sed -n '2,/^set -euo pipefail$/{/^set /d;s/^# \{0,1\}//;p;}' "$0"; }
die() { echo "build-appimage: $*" >&2; exit 1; }

BUILD=1
STRIP=1
OUT=""
while (($#)); do
  case "$1" in
    --no-build) BUILD=0 ;;
    --no-strip) STRIP=0 ;;
    --out) (($# >= 2)) || die "--out needs a directory"; OUT="$2"; shift ;;
    --out=*) OUT="${1#--out=}" ;;
    -h|--help) usage; exit 0 ;;
    *) echo "build-appimage: unknown option: $1 (see --help)" >&2; exit 2 ;;
  esac
  shift
done
if [[ -n $OUT ]]; then
  mkdir -p -- "$OUT"
  OUT="$(cd -- "$OUT" && pwd)"
fi

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT"

TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
OUT="${OUT:-$TARGET_DIR/appimage}"
VERSION="$(awk -F'"' '/^\[/ { section = $0 } section == "[workspace.package]" && $1 ~ /^version *= *$/ { print $2; exit }' Cargo.toml)"
[[ -n $VERSION ]] || die "cannot read the [workspace.package] version from Cargo.toml"
case "$(uname -m)" in
  x86_64|amd64) ARCH=x86_64 ;;
  aarch64|arm64) ARCH=aarch64 ;;
  armv7l|armhf) ARCH=armhf ;;
  i386|i686) ARCH=i686 ;;
  *) die "unsupported architecture: $(uname -m)" ;;
esac

if ((BUILD)); then
  cargo build --locked --release -p rustpy
fi
BIN="$TARGET_DIR/release/rustpy"
[[ -x $BIN ]] || die "release binary not found: $BIN (run without --no-build)"

# --- AppDir -----------------------------------------------------------------
APPDIR="$OUT/RustPy.AppDir"
rm -rf -- "$APPDIR"
install -d "$APPDIR/usr/bin" "$APPDIR/usr/share/applications" "$APPDIR/usr/share/icons/hicolor/scalable/apps"
install -m 755 "$BIN" "$APPDIR/usr/bin/rustpy"
if ((STRIP)) && command -v strip >/dev/null 2>&1; then
  strip --strip-debug "$APPDIR/usr/bin/rustpy"
fi
install -m 644 packaging/linux/rustpy.desktop "$APPDIR/usr/share/applications/rustpy.desktop"
install -m 644 packaging/linux/rustpy.svg "$APPDIR/usr/share/icons/hicolor/scalable/apps/rustpy.svg"
# appimagetool wants the desktop file, and the icon named by its Icon= key, in the AppDir root.
install -m 644 packaging/linux/rustpy.desktop "$APPDIR/rustpy.desktop"
install -m 644 packaging/linux/rustpy.svg "$APPDIR/rustpy.svg"
ln -s rustpy.svg "$APPDIR/.DirIcon"
cat > "$APPDIR/AppRun" <<'APPRUN'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
export PATH="$HERE/usr/bin:$PATH"
exec "$HERE/usr/bin/rustpy" "$@"
APPRUN
chmod 755 "$APPDIR/AppRun"

# --- appimagetool -----------------------------------------------------------
TOOL="${APPIMAGETOOL:-}"
if [[ -z $TOOL ]] && command -v appimagetool >/dev/null 2>&1; then
  TOOL="$(command -v appimagetool)"
fi
if [[ -z $TOOL ]]; then
  TOOL="$OUT/appimagetool-$ARCH.AppImage"
  if [[ ! -x $TOOL ]]; then
    URL="${APPIMAGETOOL_URL:-https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-$ARCH.AppImage}"
    echo "Downloading appimagetool from $URL" >&2
    if command -v curl >/dev/null 2>&1; then
      curl -fL --retry 3 -o "$TOOL.part" "$URL"
    elif command -v wget >/dev/null 2>&1; then
      wget -O "$TOOL.part" "$URL"
    else
      die "curl or wget is needed to download appimagetool (or set APPIMAGETOOL)"
    fi
    chmod 755 "$TOOL.part"
    mv -f -- "$TOOL.part" "$TOOL"
  fi
fi
[[ -x $TOOL ]] || die "appimagetool is not executable: $TOOL"

# APPIMAGE_EXTRACT_AND_RUN lets an AppImage-packaged appimagetool run without FUSE
# (containers, CI). appimagetool also downloads the AppImage runtime from GitHub.
OUTFILE="$OUT/RustPy-$VERSION-$ARCH.AppImage"
rm -f -- "$OUTFILE"
ARCH="$ARCH" APPIMAGE_EXTRACT_AND_RUN=1 "$TOOL" --no-appstream "$APPDIR" "$OUTFILE"
echo "AppImage: $OUTFILE"
