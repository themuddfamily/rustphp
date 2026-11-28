#!/bin/bash
# Strict clippy for macOS (aarch64-apple-darwin) from Linux, without an Apple SDK.
# Type-checks every macOS-only cfg path; C dependencies are stubbed (nothing links).
# Needs: rustup target add aarch64-apple-darwin; clang; llvm-ar; OpenSSL headers.
#   scripts/dev/mac-clippy.sh [extra cargo args]
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
export CC_aarch64_apple_darwin="$here/mac-check-clang"
export CXX_aarch64_apple_darwin="$here/mac-check-clang"
export AR_aarch64_apple_darwin=llvm-ar
export AARCH64_APPLE_DARWIN_OPENSSL_DIR=/usr
export AARCH64_APPLE_DARWIN_OPENSSL_INCLUDE_DIR=/usr/include
export AARCH64_APPLE_DARWIN_OPENSSL_LIB_DIR="/usr/lib/$(uname -m)-linux-gnu"
cargo=${CARGO:-cargo}
exec $cargo clippy --locked --workspace --all-targets --keep-going --target aarch64-apple-darwin "$@" -- -D warnings
