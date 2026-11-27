#!/usr/bin/env bash
# Builds rustphp_<version>_<arch>.snap with snapcraft from packaging/linux/snap/snapcraft.yaml
# (classic confinement, base core24).
#
# Usage: packaging/linux/build-snap.sh [--out DIR] [snapcraft options...]
#   --out DIR   output directory (default: <target dir>/snap)
#   e.g. --destructive-mode to build on this machine (an Ubuntu 24.04 host) instead of in an
#   LXD or Multipass instance, or --use-lxd. Destructive mode installs the build-packages
#   and the rustup snap on the host (snapcraft's rust plugin), and uses a private
#   RUSTUP_HOME/CARGO_HOME under the target directory so the host's toolchains are untouched.
#
# snapcraft expects snap/snapcraft.yaml in the project root, so the script stages a copy of
# the repository (without target/ and .git) in <target dir>/snap-staging with the file
# there, and runs snapcraft in it. Install the result with
#   sudo snap install --classic --dangerous <target dir>/snap/rustphp_<version>_<arch>.snap
#
# Requires snapcraft (`sudo snap install snapcraft --classic`). CARGO_TARGET_DIR is honoured.
set -euo pipefail

usage() { sed -n '2,/^set -euo pipefail$/{/^set /d;s/^# \{0,1\}//;p;}' "$0"; }
die() { echo "build-snap: $*" >&2; exit 1; }

OUT=""
ARGS=()
while (($#)); do
  case "$1" in
    --out) (($# >= 2)) || die "--out needs a directory"; OUT="$2"; shift ;;
    --out=*) OUT="${1#--out=}" ;;
    -h|--help) usage; exit 0 ;;
    *) ARGS+=("$1") ;;
  esac
  shift
done
if [[ -n $OUT ]]; then
  mkdir -p -- "$OUT"
  OUT="$(cd -- "$OUT" && pwd)"
fi

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT"
command -v snapcraft >/dev/null 2>&1 || die "snapcraft not found (sudo snap install snapcraft --classic)"
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
case "$TARGET_DIR" in
  /*) ;;
  *) TARGET_DIR="$ROOT/$TARGET_DIR" ;;
esac
OUT="${OUT:-$TARGET_DIR/snap}"
STAGE="$TARGET_DIR/snap-staging"

rm -rf -- "$STAGE"
mkdir -p -- "$STAGE/snap" "$OUT"
# The sources, without build output (which also holds the staging directory), VCS data or
# earlier packages.
EXCLUDES=(--exclude=./target --exclude=./.git --exclude=./.claude --exclude=./.flatpak-builder --exclude='*.snap')
if [[ $TARGET_DIR == "$ROOT"/* ]]; then
  EXCLUDES+=("--exclude=./${TARGET_DIR#"$ROOT"/}")
fi
tar -C "$ROOT" "${EXCLUDES[@]}" -cf - . | tar -C "$STAGE" -xf -
cp packaging/linux/snap/snapcraft.yaml "$STAGE/snap/snapcraft.yaml"

# Destructive mode builds on this machine. snapcraft's rust plugin does not see a rustup
# toolchain from inside the snapcraft snap, so it installs the rustup snap and runs
# `rustup update stable && rustup default stable`, which would change the host's ~/.rustup.
# Give it private RUSTUP_HOME/CARGO_HOME under the target directory instead (deleted with it);
# set RUSTPHP_SNAP_HOST_RUSTUP=1 to use the host's toolchains deliberately.
for arg in ${ARGS[@]+"${ARGS[@]}"}; do
  if [[ $arg == --destructive-mode && -z ${RUSTPHP_SNAP_HOST_RUSTUP:-} ]]; then
    export RUSTUP_HOME="$TARGET_DIR/snap-rustup" CARGO_HOME="$TARGET_DIR/snap-cargo"
    mkdir -p -- "$RUSTUP_HOME" "$CARGO_HOME"
    echo "build-snap: destructive mode: private RUSTUP_HOME=$RUSTUP_HOME, CARGO_HOME=$CARGO_HOME" >&2
  fi
done
(cd "$STAGE" && snapcraft pack ${ARGS[@]+"${ARGS[@]}"})
found=0
for snap in "$STAGE"/*.snap; do
  [[ -f $snap ]] || continue
  mv -f -- "$snap" "$OUT/"
  echo "Snap: $OUT/$(basename -- "$snap")"
  found=1
done
((found)) || die "snapcraft did not produce a .snap in $STAGE"
