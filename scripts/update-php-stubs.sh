#!/usr/bin/env bash
# Regenerates the bundled reference-vendor reference-ide-stubs (Apache-2.0) at a pinned
# commit: crates/rustphp-index/reference-ide-stubs/{reference-ide-stubs.tar.gz,LICENSE,
# THIRD_PARTY_REVISION}. Only the extension directories' .php files are kept
# (no tests or tooling). Afterwards run packaging/update-notices.py.
# Usage: scripts/update-reference-ide-stubs.sh [commit]
set -euo pipefail
commit="${1:-912ae721089fc48534d3a5795997ee8a2802b8cd}"
here="$(cd "$(dirname "$0")/.." && pwd)"
out="$here/crates/rustphp-index/reference-ide-stubs"
work="$(mktemp -d "${TMPDIR:-/tmp}/reference-ide-stubs.XXXXXX")"
trap 'rm -rf "$work"' EXIT
git -C "$work" init -q
git -C "$work" remote add origin https://github.com/reference-vendor/reference-ide-stubs.git
git -C "$work" fetch -q --depth 1 origin "$commit"
git -C "$work" checkout -q FETCH_HEAD
date="$(git -C "$work" log -1 --format=%cI)"
cd "$work"
find . -mindepth 2 -name '*.php' \
    -not -path './.git/*' -not -path './tests/*' -not -path './.github/*' \
    | sed 's#^\./##' | LC_ALL=C sort > "$work/files.txt"
mkdir -p "$out"
tar --format=ustar --owner=0 --group=0 --numeric-owner --mtime="$date" \
    -cf - -T "$work/files.txt" | gzip -9n > "$out/reference-ide-stubs.tar.gz"
cp LICENSE "$out/LICENSE"
cat > "$out/THIRD_PARTY_REVISION" <<NOTE
reference-vendor reference-ide-stubs — https://github.com/reference-vendor/reference-ide-stubs
Commit: $commit ($date)
License: Apache License 2.0 (see LICENSE beside this file)
Contents: the .php files of every extension directory, unmodified, packed into
reference-ide-stubs.tar.gz by scripts/update-reference-ide-stubs.sh ($(wc -l < "$work/files.txt") files).
NOTE
echo "Wrote $out ($(du -h "$out/reference-ide-stubs.tar.gz" | cut -f1))"
