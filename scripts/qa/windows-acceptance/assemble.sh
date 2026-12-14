#!/usr/bin/env bash
# Assemble the all-in-one Windows acceptance pack from Linux/WSL (never runs a
# Windows executable). Usage:
#
#   scripts/qa/windows-acceptance/assemble.sh <empty output dir>
#
# Cross-builds with cargo-xwin (x86_64-pc-windows-msvc, release, as release.yml):
#   rustphp.exe (native-web-preview), windows_platform_acceptance.exe,
#   windows_browser_acceptance.exe, windows_chromium_diagnostic.exe (rustphp-ui
#   examples) and windows_php_acceptance.exe (rustphp-project, PHP-only).
# Stages the MSI source (rustphp.wxs), the Inno Setup source tree, an MSIX layout
# (AppxManifest from packaging/windows/msix/identity.env) with a throw-away test
# signing certificate (.pfx for signtool, .cer for trust), the existing qa/windows
# scripts and Run-Acceptance.ps1. Honours CARGO_TARGET_DIR; the caller applies the
# shared build slot and CPU caps.
set -euo pipefail
cd "$(dirname "$0")/../../.."
root=$PWD
out="${1:?usage: assemble.sh <empty output dir>}"
if [[ -d "$out" && -n "$(find "$out" -mindepth 1 -maxdepth 1 -print -quit)" ]]; then
    echo "Output directory must be empty: $out" >&2
    exit 2
fi
target_dir="$(realpath -m "${CARGO_TARGET_DIR:-$root/target}")"
triple=x86_64-pc-windows-msvc
jobs="${CARGO_BUILD_JOBS:-2}"

cargo xwin build --locked --release -j"$jobs" --target "$triple" -p rustphp --features native-web-preview
cargo xwin build --locked --release -j"$jobs" --target "$triple" -p rustphp-ui --features native-web-preview,dev-examples \
    --example windows_platform_acceptance --example windows_browser_acceptance --example windows_chromium_diagnostic
cargo xwin build --locked --release -j"$jobs" --target "$triple" -p rustphp-project --no-default-features --features dev-examples \
    --example windows_php_acceptance

bin="$target_dir/$triple/release"
mkdir -p "$out"
cp "$bin/rustphp.exe" "$out/"
for example in windows_platform_acceptance windows_browser_acceptance windows_chromium_diagnostic windows_php_acceptance; do
    cp "$bin/examples/$example.exe" "$out/"
done
cp scripts/qa/windows-acceptance/Run-Acceptance.ps1 scripts/qa/windows-acceptance/README.txt "$out/"
cp qa/windows/run-windows-acceptance-2.ps1 qa/windows/run-chromium-diagnostic.ps1 \
    qa/windows/run-msix-acceptance.ps1 qa/windows/run-php-acceptance.ps1 \
    qa/windows/check-native-icon.ps1 "$out/"
python3 packaging/update-notices.py --packaged "$out/THIRD-PARTY-NOTICES.txt" >/dev/null
cp packaging/windows/rustphp.wxs "$out/"

# Inno Setup source tree: rustphp.iss resolves ..\generated\THIRD-PARTY-NOTICES.txt.
mkdir -p "$out/installer-src/packaging/windows"
cp packaging/windows/rustphp.iss packaging/windows/pstorm.cmd packaging/windows/rustphp.ico \
    "$out/installer-src/packaging/windows/"
mkdir -p "$out/installer-src/packaging/generated"
cp "$out/THIRD-PARTY-NOTICES.txt" "$out/installer-src/packaging/generated/"

# MSIX layout, packed and signed on Windows with the SDK's makeappx/signtool.
declare -A id=()
while IFS= read -r line; do
    line="${line%$'\r'}"
    [[ -z "$line" || "$line" == \#* || "$line" != *=* ]] && continue
    id["${line%%=*}"]="${line#*=}"
done < packaging/windows/msix/identity.env
cargo_version="$(sed -n '/^\[workspace.package\]/,/^\[/{s/^version = "\(.*\)"/\1/p}' Cargo.toml | head -n1)"
base="${cargo_version%%[-+]*}"
IFS=. read -r v1 v2 v3 <<<"$base"
# Store packages may not start with 0: package major = Cargo major + 1 (0.1.0 -> 1.1.0.0).
msix_version="$(( ${v1:-0} + 1 )).${v2:-0}.${v3:-0}.0"
xml_escape() { local s="$1"; s="${s//&/&amp;}"; s="${s//</&lt;}"; s="${s//>/&gt;}"; s="${s//\"/&quot;}"; printf '%s' "$s"; }
sed_escape() { printf '%s' "$1" | sed -e 's/[\\&|]/\\&/g'; }
stage="$out/msix-stage"
mkdir -p "$stage/Assets"
cp "$bin/rustphp.exe" "$out/THIRD-PARTY-NOTICES.txt" "$stage/"
printf 'msix\r\n' > "$stage/rustphp-install.kind"
cp packaging/windows/msix/Assets/*.png "$stage/Assets/"
sed -e "s|@IDENTITY_NAME@|$(sed_escape "$(xml_escape "${id[IDENTITY_NAME]}")")|g" \
    -e "s|@PUBLISHER@|$(sed_escape "$(xml_escape "${id[PUBLISHER]}")")|g" \
    -e "s|@PUBLISHER_DISPLAY_NAME@|$(sed_escape "$(xml_escape "${id[PUBLISHER_DISPLAY_NAME]}")")|g" \
    -e "s|@DISPLAY_NAME@|$(sed_escape "$(xml_escape "${id[DISPLAY_NAME]}")")|g" \
    -e "s|@VERSION@|$msix_version|g" -e "s|@ARCH@|x64|g" \
    packaging/windows/msix/AppxManifest.xml.in > "$stage/AppxManifest.xml"
if grep -q '@[A-Z_]*@' "$stage/AppxManifest.xml"; then echo "unsubstituted MSIX placeholder" >&2; exit 1; fi
keys="$(mktemp -d)"
trap 'rm -rf "$keys"' EXIT
subject="/$(printf '%s' "${id[PUBLISHER]}" | sed -e 's/, */\//g')"
openssl req -x509 -newkey rsa:3072 -sha256 -nodes -days 60 -keyout "$keys/key.pem" -out "$keys/cert.pem" \
    -subj "$subject" -addext "basicConstraints=critical,CA:FALSE" \
    -addext "keyUsage=critical,digitalSignature" -addext "extendedKeyUsage=codeSigning" 2>/dev/null
openssl pkcs12 -export -inkey "$keys/key.pem" -in "$keys/cert.pem" -out "$out/rustphp-msix-test.pfx" \
    -passout pass:rustphp-test -keypbe AES-256-CBC -certpbe AES-256-CBC -macalg sha256
openssl x509 -in "$keys/cert.pem" -outform DER -out "$out/rustphp-msix-test.cer"

# A tiny project for the PHP preview check.
mkdir -p "$out/sample-project"
cat > "$out/sample-project/index.php" <<'PHP'
<?php
declare(strict_types=1);
$version = PHP_VERSION;
?>
<!doctype html>
<html lang="en">
<head><meta charset="utf-8"><title>RustPHP preview</title></head>
<body>
<h1>Hello from PHP <?= htmlspecialchars($version) ?></h1>
<p>Served at <?= htmlspecialchars($_SERVER['HTTP_HOST'] ?? 'cli') ?>.</p>
</body>
</html>
PHP

{
    echo "version: $cargo_version"
    echo "commit: $(git rev-parse --short HEAD)$(git diff --quiet HEAD -- crates qa packaging scripts || echo '+dirty')"
    echo "built: $(date -u +%Y-%m-%dT%H:%M:%SZ) ($triple, release, native-web-preview)"
} > "$out/pack-info.txt"
(cd "$out" && find . -type f ! -name SHA256SUMS -printf '%P\n' | sort | xargs -d '\n' sha256sum -- > SHA256SUMS)
ls -la "$out"
