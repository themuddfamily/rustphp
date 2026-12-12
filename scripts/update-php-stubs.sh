#!/usr/bin/env bash
# Build independently sourced PHP stubs. All inputs are immutable Git commits.
# Optional local checkouts avoid downloading inputs during repeat generation.
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
root="${TMPDIR:-${RUSTPHP_TMPDIR:-}}"
if [[ -z "$root" || ! -d "$root" ]]; then
    echo 'Set TMPDIR to an existing RustPHP temporary root.' >&2
    exit 2
fi
work="$(mktemp -d "$root/stub-generation.XXXXXX")"
trap 'rm -rf "$work"' EXIT
fetch() {
    local repo="$1" commit="$2" destination="$3"
    git -C "$destination" init -q
    git -C "$destination" fetch -q --depth 1 "$repo" "$commit"
    git -C "$destination" checkout -q --detach FETCH_HEAD
}
phpstan="${PHP8_STUBS_SOURCE:-$work/php8}"
php_src="${PHP_SRC_SOURCE:-$work/php-src}"
if [[ ! -d "$phpstan" ]]; then
    mkdir -p "$phpstan"
    fetch https://github.com/phpstan/php-8-stubs.git d6bffbcc3afad4eb789240915e3690eefcc3e279 "$phpstan"
fi
if [[ ! -d "$php_src" ]]; then
    mkdir -p "$php_src"
    fetch https://github.com/php/php-src.git 685e99655ae97c667950f7f7d176985958718f56 "$php_src"
fi
manual="${PHP_MANUAL_SOURCE:-$work/doc-extensions}"
if [[ ! -d "$manual" ]]; then
    mkdir -p "$manual"
    fetch https://github.com/php/doc-extensions.git ee9166267b0e0313b1ccddc97f50065f26f44136 "$manual"
fi
redis="${PHPREDIS_SOURCE:-$work/phpredis}"
if [[ ! -d "$redis" ]]; then
    mkdir -p "$redis"
    fetch https://github.com/phpredis/phpredis.git 4b2f460a81916fcca2323c10296f73eaff7e90e3 "$redis"
fi
xdebug="${XDEBUG_SOURCE:-$work/xdebug}"
if [[ ! -d "$xdebug" ]]; then
    mkdir -p "$xdebug"
    fetch https://github.com/xdebug/xdebug.git 61a5212380bbd6f4f173ac4b869ba43fc8f5168f "$xdebug"
fi
python3 "$here/scripts/build-php-stubs.py" "$phpstan" "$php_src" "$manual" "$redis" "$xdebug" "$here/crates/rustphp-index/php-stubs"
