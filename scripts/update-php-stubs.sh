#!/usr/bin/env bash
# Build independently sourced PHP stubs. All inputs are immutable Git commits.
# Optional local checkouts avoid downloading inputs during repeat generation.
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
root="${TMPDIR:-${RUSTPHP_TMPDIR:-$here/target}}"
mkdir -p -- "$root"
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
amqp="${AMQP_SOURCE:-$work/php-amqp}"
if [[ ! -d "$amqp" ]]; then
    mkdir -p "$amqp"
    fetch https://github.com/php-amqp/php-amqp.git 45ffedcc3103930bca56ff4fc6fecab8786c5860 "$amqp"
fi
ast="${AST_SOURCE:-$work/php-ast}"
if [[ ! -d "$ast" ]]; then
    mkdir -p "$ast"
    fetch https://github.com/nikic/php-ast.git 208c2942859bc6f4e9a4dcb9ed82b4c1154447f2 "$ast"
fi
msgpack="${MSGPACK_SOURCE:-$work/msgpack-php}"
if [[ ! -d "$msgpack" ]]; then
    mkdir -p "$msgpack"
    fetch https://github.com/msgpack/msgpack-php.git 4a6890850a9065f9a211951df4fc39c5a4c498ab "$msgpack"
fi
rdkafka="${RDKAFKA_SOURCE:-$work/php-rdkafka}"
if [[ ! -d "$rdkafka" ]]; then
    mkdir -p "$rdkafka"
    fetch https://github.com/arnaud-lb/php-rdkafka.git 1686d4b78657fb678488afa6d27c92e1a73a186b "$rdkafka"
fi
brotli="${BROTLI_SOURCE:-$work/brotli}"
if [[ ! -d "$brotli" ]]; then
    mkdir -p "$brotli"
    fetch https://github.com/kjdev/php-ext-brotli.git 6d7ab948d8847e519f0234f96c25340b922457c5 "$brotli"
fi
zstd="${ZSTD_SOURCE:-$work/zstd}"
if [[ ! -d "$zstd" ]]; then
    mkdir -p "$zstd"
    fetch https://github.com/kjdev/php-ext-zstd.git 76542b4551a7d97a44924390b7a3b0bc56f8812d "$zstd"
fi
opentelemetry="${OPENTELEMETRY_SOURCE:-$work/opentelemetry}"
if [[ ! -d "$opentelemetry" ]]; then
    mkdir -p "$opentelemetry"
    fetch https://github.com/open-telemetry/opentelemetry-php-instrumentation.git 55f23a9b4bb19cb8b6fdea02842ae92b547e4640 "$opentelemetry"
fi
php74="${PHP74_SOURCE:-$work/php74}"
if [[ ! -d "$php74" ]]; then
    mkdir -p "$php74"
    fetch https://github.com/php/php-src.git dca8d5565b947270a29f232bc54efd9df3b92b94 "$php74"
fi
python3 "$here/scripts/build-php-stubs.py" "$phpstan" "$php_src" "$manual" "$redis" "$xdebug" "$amqp" "$ast" "$msgpack" "$rdkafka" "$brotli" "$zstd" "$opentelemetry" "$php74" "$here/crates/rustphp-index/php-stubs"
