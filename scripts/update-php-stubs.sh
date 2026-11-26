#!/usr/bin/env bash
# Regenerates the bundled PHP runtime stubs (Apache-2.0) at a pinned commit:
# crates/rustphp-index/php-stubs/{php-stubs.tar.gz,REVISION}. Only the extension
# directories' .php files are kept (no tests or tooling), plus the upstream
# LICENSE and the provenance (THIRD_PARTY_REVISION) as archive members (Apache-2.0 §4: its copyright notice ships with
# the stubs; rustphp_index::php::stubs::license_text() reads it).
#
# Usage: PHP_STUBS_REPO=<git URL of the upstream PHP stubs> scripts/update-php-stubs.sh [commit]
#    or: scripts/update-php-stubs.sh <commit> <git URL>
# Then update STUBS_COMMIT in crates/rustphp-index/src/php/stubs.rs and run
# packaging/update-notices.py.
set -euo pipefail
commit="${1:-912ae721089fc48534d3a5795997ee8a2802b8cd}"
repo="${2:-${PHP_STUBS_REPO:-}}"
if [ -z "$repo" ]; then
    echo "Set PHP_STUBS_REPO (or pass the repository URL as the second argument)." >&2
    exit 2
fi
here="$(cd "$(dirname "$0")/.." && pwd)"
out="$here/crates/rustphp-index/php-stubs"
work="$(mktemp -d "${TMPDIR:-/tmp}/php-stubs.XXXXXX")"
trap 'rm -rf "$work"' EXIT
git -C "$work" init -q
git -C "$work" remote add origin "$repo"
git -C "$work" fetch -q --depth 1 origin "$commit"
git -C "$work" checkout -q FETCH_HEAD
date="$(git -C "$work" log -1 --format=%cI)"
cd "$work"
find . -mindepth 2 -name '*.php' \
    -not -path './.git/*' -not -path './tests/*' -not -path './.github/*' \
    | sed 's#^\./##' | LC_ALL=C sort > "$work/files.txt"
php_files=$(grep -c '\.php$' "$work/files.txt")
mkdir -p "$out"
cat > "$out/REVISION" <<NOTE
Bundled PHP runtime stubs (Apache License 2.0) — the upstream PHP stubs repository of the reference IDE.
Commit: $commit ($date)
License: Apache License 2.0; the upstream LICENSE (with its copyright notice) is the
\`LICENSE\` member of php-stubs.tar.gz (rustphp_index::php::stubs::license_text()).
Contents: the .php files of every extension directory, unmodified, plus LICENSE, packed
into php-stubs.tar.gz by scripts/update-php-stubs.sh ($php_files .php files).
NOTE
# The provenance travels inside the archive too (packaging/update-notices.py --packaged).
cp "$out/REVISION" "$work/THIRD_PARTY_REVISION"
printf 'LICENSE\nTHIRD_PARTY_REVISION\n' >> "$work/files.txt"
tar --format=ustar --owner=0 --group=0 --numeric-owner --mtime="$date" \
    -cf - -T "$work/files.txt" | gzip -9n > "$out/php-stubs.tar.gz"
echo "Wrote $out ($(du -h "$out/php-stubs.tar.gz" | cut -f1))"
