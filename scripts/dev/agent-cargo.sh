#!/usr/bin/env bash
# Capped, disk-guarded cargo for RustPHP agents (installed as /tmp/rustpy-work/cargo.sh;
# reinstall from scripts/dev/agent-cargo.sh after a reboot). Shared target /root/rustphp/target.
#
# Worktree routing (docs/build-footprint.md, "Worktrees and a shared target directory"):
# cargo names a workspace crate's artifacts from its path relative to the workspace,
# so worktrees building into one target reuse each other's artifacts ("Fresh" for
# code compiled from another worktree's sources). Build commands started inside a
# linked worktree therefore run in ONE build checkout ($RUSTPHP_BUILD_DIR): under a
# lock the worktree is mirrored there (rsync --checksum, changed files get a new
# mtime), then cargo runs there in the same relative directory. Builds from the main
# checkout /root/rustphp, and commands that edit sources or the lockfile (fmt, fix,
# update, add, ...), run in place.
#   RUSTPHP_CARGO_DIRECT=1   run in place even from a worktree
#   RUSTPHP_CARGO_DRYRUN=1   print the routing decision, do not run cargo
set -euo pipefail
avail_gb=$( (df -BG --output=avail / || true) | tail -1 | tr -dc 0-9); avail_gb=${avail_gb:-999}
tgt_gb=$( (du -s -BG /root/rustphp/target 2>/dev/null || true) | cut -f1 | tr -dc 0-9); tgt_gb=${tgt_gb:-0}
if [ "$avail_gb" -lt 60 ]; then echo "cargo.sh: REFUSED — only ${avail_gb}G free on /. Tell the orchestrator." >&2; exit 97; fi
if [ "$tgt_gb" -gt 180 ]; then echo "cargo.sh: REFUSED — shared target is ${tgt_gb}G (>180G). Tell the orchestrator." >&2; exit 98; fi
export CARGO_TARGET_DIR=/root/rustphp/target
export CARGO_BUILD_JOBS=24 RAYON_NUM_THREADS=8 RUST_TEST_THREADS=8
mkdir -p /tmp/rustpy-work/tmp; export TMPDIR=/tmp/rustpy-work/tmp
export CARGO_INCREMENTAL=0
main=/root/rustphp
build="${RUSTPHP_BUILD_DIR:-/root/.cache/rustphp-build}"

run_cargo() { exec nice -n 10 taskset -c "${RUSTPHP_CPUS:-0-23}" cargo "$@"; }

# The cargo subcommand: first argument that is not an option or +toolchain.
sub=""
for a in "$@"; do
    case "$a" in
        +*|-*) ;;
        *) sub="$a"; break ;;
    esac
done
case "$sub" in
    build|b|check|c|test|t|run|r|bench|clippy|doc|rustc|rustdoc|nextest|llvm-cov) routed_cmd=1 ;;
    *) routed_cmd=0 ;;
esac
for a in "$@"; do
    case "$a" in --fix|--allow-dirty|--allow-staged) routed_cmd=0 ;; esac
done

top="$(git rev-parse --show-toplevel 2>/dev/null || true)"
common="$(git rev-parse --path-format=absolute --git-common-dir 2>/dev/null || true)"
route=direct
if [ "${RUSTPHP_CARGO_DIRECT:-0}" != 1 ] && [ "$routed_cmd" = 1 ] && [ -n "$top" ] \
    && [ "$top" != "$main" ] && [ "$common" = "$main/.git" ]; then
    route=build-checkout
fi
if [ "${RUSTPHP_CARGO_DRYRUN:-0}" = 1 ]; then
    echo "cargo.sh: route=$route sub=${sub:-none} top=${top:-none} build=$build" >&2
    exit 0
fi
[ "$route" = direct ] && run_cargo "$@"

rel="${PWD#"$top"}"
# The build checkout has its OWN target dir: cargo names path-crate artifacts the
# same in every checkout and bakes CARGO_MANIFEST_DIR into them, so sharing
# /root/rustphp/target let main reuse binaries that point at another tree.
export CARGO_TARGET_DIR="${RUSTPHP_BUILD_TARGET:-$build-target}"
mkdir -p "$build"
exec 9>"$build.lock"
if ! flock -n 9; then
    echo "cargo.sh: waiting for the build checkout lock ($build.lock)" >&2
    flock 9
fi
rsync -rlpD --checksum --delete --exclude .git --exclude /target "$top/" "$build/"
marker="$(mktemp)"
echo "cargo.sh: building $top in the build checkout $build" >&2
cd "$build$rel"
status=0
nice -n 10 taskset -c "${RUSTPHP_CPUS:-0-23}" cargo "$@" || status=$?
# Files the run wrote into the build checkout are not copied back.
written="$(find "$build" -path "$build/target" -prune -o -type f -newer "$marker" -print 2>/dev/null | head -20)"
rm -f "$marker"
if [ -n "$written" ]; then
    echo "cargo.sh: these files were written in the build checkout, not in $top:" >&2
    echo "$written" | sed "s|^$build/|  |" >&2
fi
exit "$status"
