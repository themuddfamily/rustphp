#!/usr/bin/env bash
# Cargo for git worktrees that share one target directory.
#
#   scripts/dev/wt-cargo.sh <cargo args...>     (run from inside any worktree)
#
# Why: cargo names a workspace crate's artifacts from its path *relative to the
# workspace*, so every worktree maps to the same files in a shared target dir.
# A build in worktree A can then report "Fresh" for artifacts compiled from
# worktree B's (different) sources: measured, see docs/build-footprint.md.
# Separate target dirs per worktree avoid that but copy every executable.
#
# This script builds every worktree from one fixed build checkout instead:
# under a lock, it mirrors the calling worktree's files into
# $RUSTPHP_BUILD_DIR. rsync compares checksums and gives changed files a new
# mtime, so cargo rebuilds exactly what differs. Then it runs cargo there with
# the shared target dir. Artifacts are never shared between different sources,
# and nothing is duplicated per worktree.
#
# Environment: RUSTPHP_BUILD_DIR (default /tmp/rustpy-work/build), CARGO
# (default: /tmp/rustpy-work/cargo.sh when present, else cargo).
set -euo pipefail
src="$(git rev-parse --show-toplevel)"
build="${RUSTPHP_BUILD_DIR:-/tmp/rustpy-work/build}"
cargo_cmd="${CARGO:-}"
if [ -z "$cargo_cmd" ]; then
    if [ -x /tmp/rustpy-work/cargo.sh ]; then cargo_cmd=/tmp/rustpy-work/cargo.sh; else cargo_cmd=cargo; fi
fi
mkdir -p "$build"
exec 9>"$build.lock"
flock 9
# No -t: unchanged files keep their mtime, changed ones get "now".
rsync -rlpD --checksum --delete --exclude .git --exclude /target "$src/" "$build/"
echo "wt-cargo: $src -> $build" >&2
cd "$build"
"$cargo_cmd" "$@"
