#!/usr/bin/env bash
# Regenerates crates/rustphp-project/data/php_ini_directives.json from the local
# PHP: built-in defaults (no php.ini), every shared extension loaded, and the
# documentation comments of php.ini-development.
#   scripts/gen-php-ini-directives.sh [php] [php.ini-development]
set -euo pipefail
cd "$(dirname "$0")/.."
php="${1:-php}"
version="$("$php" -n -r 'echo PHP_MAJOR_VERSION.".".PHP_MINOR_VERSION;')"
template="${2:-/usr/lib/php/$version/php.ini-development}"
extdir="$("$php" -n -r 'echo ini_get("extension_dir");')"
args=(-n)
# Dependencies first (mysqli needs mysqlnd, pdo_* need pdo, …).
ordered=()
for first in mysqlnd pdo xml dom; do
    [ -f "$extdir/$first.so" ] && ordered+=("$extdir/$first.so")
done
for so in "$extdir"/*.so; do
    case " ${ordered[*]} " in *" $so "*) ;; *) ordered+=("$so") ;; esac
done
for so in "${ordered[@]}"; do
    name="$(basename "$so" .so)"
    case "$name" in
        opcache|xdebug) args+=(-d "zend_extension=$so") ;;
        # Loaded through their dependencies below.
        *) args+=(-d "extension=$so") ;;
    esac
done
"$php" "${args[@]}" -d display_startup_errors=0 -d log_errors=0 \
    scripts/gen-php-ini-directives.php "$template" crates/rustphp-project/data/php_ini_directives.json
