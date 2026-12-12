#!/usr/bin/env bash
# Runs as root inside the WSL distribution on the acceptance runner: PHP CLI with
# Xdebug installed but not enabled (the acceptance interpreter loads it per run
# with -dzend_extension=xdebug.so), plus the tools the host resolver relies on.
set -euxo pipefail
export DEBIAN_FRONTEND=noninteractive
apt-get update
apt-get install -y --no-install-recommends php-cli php-xml php-mbstring php-xdebug php-zip php-curl composer unzip iproute2 ca-certificates
phpdismod -s ALL xdebug || true
php -v
composer --version
php -dzend_extension=xdebug.so -r 'echo "xdebug ", phpversion("xdebug"), PHP_EOL;'
uname -a
cat /proc/version
(command -v wslinfo && wslinfo --networking-mode) || echo "wslinfo: not available"
ip -4 route show default || true
cat /proc/net/route || true
cat /etc/resolv.conf || true
