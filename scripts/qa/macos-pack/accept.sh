#!/usr/bin/env bash
# macOS acceptance of the RustPHP disk image, the installed app and its web preview.
# Run on a macOS CI runner (.github/workflows/accept-macos-pack.yml): it installs the app
# into /Applications and opens visible windows (the IDE, Safari and other browsers), so
# do not run it on a desktop somebody is using.
#
# Usage: scripts/qa/macos-pack/accept.sh <RustPHP-*.dmg> <macos_browser_acceptance> <out dir>
#
# Every check is recorded in <out>/results.tsv (PASS/FAIL/INFO, name, detail) and the run
# continues after a failure; the exit status is 1 when any check failed. Screenshots and
# reports are written to <out> for inspection.
set -uo pipefail

DMG="${1:?disk image}"
PROBE="${2:?macos_browser_acceptance binary}"
OUT="${3:?output directory}"
ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../../.." && pwd)"
HERE="$ROOT/scripts/qa/macos-pack"
mkdir -p "$OUT"
OUT="$(cd "$OUT" && pwd)"
RESULTS="$OUT/results.tsv"
: > "$RESULTS"
FAILED=0
record() { printf '%s\t%s\t%s\n' "$1" "$2" "${3:-}" | tee -a "$RESULTS"; }
pass() { record PASS "$1" "${2:-}"; }
fail() { record FAIL "$1" "${2:-}"; FAILED=1; }
info() { record INFO "$1" "${2:-}"; }
# check <name> <command...>: PASS when the command succeeds; its output goes to the log.
check() {
  local name="$1"; shift
  if "$@" >>"$OUT/commands.log" 2>&1; then pass "$name"; else fail "$name" "exit $? ($*)"; fi
}
expect_eq() { # name actual expected
  if [[ $2 == "$3" ]]; then pass "$1" "$2"; else fail "$1" "got '$2', expected '$3'"; fi
}
shot() { screencapture -x "$OUT/$1" 2>>"$OUT/commands.log" || info "screencapture $1" "failed"; }

VERSION="$(awk -F'"' '/^\[/ { section = $0 } section == "[workspace.package]" && $1 ~ /^version *= *$/ { print $2; exit }' "$ROOT/Cargo.toml")"
{
  sw_vers; uname -a; sysctl -n machdep.cpu.brand_string hw.ncpu hw.memsize hw.model
  system_profiler SPDisplaysDataType SPHardwareDataType 2>/dev/null
} > "$OUT/environment.txt" 2>&1
info "host" "$(sw_vers -productName) $(sw_vers -productVersion) $(uname -m) $(sysctl -n hw.model)"
info "disk image" "$(basename "$DMG") $(stat -f %z "$DMG") bytes sha256 $(shasum -a 256 "$DMG" | cut -d' ' -f1)"

# --- 1. disk image ------------------------------------------------------------
check "dmg: hdiutil verify" hdiutil verify "$DMG"
MOUNT="$(mktemp -d /tmp/rustphp-dmg.XXXXXX)"
if hdiutil attach "$DMG" -nobrowse -readonly -mountpoint "$MOUNT" >>"$OUT/commands.log" 2>&1; then
  pass "dmg: mounts read-only"
else
  fail "dmg: mounts read-only"; exit 1
fi
ls -la "$MOUNT" > "$OUT/dmg-listing.txt"
[[ -d $MOUNT/RustPHP.app ]] && pass "dmg: contains RustPHP.app" || fail "dmg: contains RustPHP.app"
expect_eq "dmg: Applications drop link" "$(readlink "$MOUNT/Applications" 2>/dev/null)" "/Applications"
expect_eq "dmg: volume name" "$(diskutil info "$MOUNT" | awk -F': *' '/Volume Name/ { print $2 }')" "RustPHP"
check "dmg: signature of the app verifies on the image" codesign --verify --deep --strict --verbose=2 "$MOUNT/RustPHP.app"

# --- 2. install (drag to Applications) and bundle layout -----------------------
APP=/Applications/RustPHP.app
rm -rf "$APP"
check "install: copy to /Applications" ditto "$MOUNT/RustPHP.app" "$APP"
hdiutil detach "$MOUNT" >>"$OUT/commands.log" 2>&1 && pass "dmg: detaches" || fail "dmg: detaches"
( cd "$APP" && find . -print | sort ) > "$OUT/bundle-files.txt"
for item in Contents/MacOS/rustphp Contents/bin/rustphp Contents/bin/pstorm; do
  [[ -x $APP/$item && ! -d $APP/$item ]] && pass "bundle: $item is executable" || fail "bundle: $item is executable"
done
for item in Contents/Info.plist Contents/PkgInfo Contents/Resources/rustphp.icns Contents/Resources/THIRD-PARTY-NOTICES.txt; do
  [[ -s $APP/$item ]] && pass "bundle: $item" || fail "bundle: $item"
done
expect_eq "bundle: PkgInfo" "$(cat "$APP/Contents/PkgInfo")" "APPL????"
notices="$APP/Contents/Resources/THIRD-PARTY-NOTICES.txt"
info "bundle: notices" "$(wc -c < "$notices" | tr -d ' ') bytes, $(grep -c '' "$notices") lines"
grep -q 'RustPHP — bundled third-party resource notices' "$notices" && pass "bundle: notices header" || fail "bundle: notices header"
if grep -qiE 'pycharm|\.pyi\b' "$APP/Contents/Info.plist"; then fail "bundle: no Python identity in Info.plist"; else pass "bundle: no Python identity in Info.plist"; fi

# --- 3. Info.plist, icon --------------------------------------------------------
check "plist: plutil -lint" plutil -lint "$APP/Contents/Info.plist"
python3 "$HERE/check_plist.py" "$APP/Contents/Info.plist" "$VERSION" 2>&1 | while IFS=$'\t' read -r status name detail; do
  printf '%s\t%s\t%s\n' "$status" "$name" "$detail" | tee -a "$RESULTS"
done
ICONSET="$(mktemp -d /tmp/rustphp-icon.XXXXXX)/rustphp.iconset"
if iconutil -c iconset "$APP/Contents/Resources/rustphp.icns" -o "$ICONSET" >>"$OUT/commands.log" 2>&1; then
  sizes="$(for png in "$ICONSET"/*.png; do sips -g pixelWidth "$png" | awk '/pixelWidth/ { print $2 }'; done | sort -n | uniq | tr '\n' ' ')"
  expect_eq "icon: icns sizes" "$sizes" "16 32 64 128 256 512 1024 "
  cp "$ICONSET/icon_256x256.png" "$OUT/icon-256.png" 2>/dev/null
else
  fail "icon: iconutil reads rustphp.icns"
fi

# --- 4. binary: architectures, libraries, deployment target ---------------------
BIN="$APP/Contents/MacOS/rustphp"
expect_eq "binary: architectures" "$(lipo -archs "$BIN" | tr ' ' '\n' | sort | tr '\n' ' ')" "arm64 x86_64 "
otool -L "$BIN" > "$OUT/otool-rustphp.txt" 2>&1
external="$(awk '/^[[:space:]]/ { print $1 }' "$OUT/otool-rustphp.txt" | grep -vE '^(/usr/lib/|/System/|@executable_path/\.\./Frameworks/)' | sort -u | tr '\n' ' ')"
expect_eq "binary: no library outside macOS and the bundle" "$external" ""
for lib in $(awk '/^[[:space:]]/ { print $1 }' "$OUT/otool-rustphp.txt" | grep '^@executable_path' | sort -u); do
  file="$APP/Contents/Frameworks/$(basename "$lib")"
  if [[ -f $file ]]; then
    pass "bundle: $(basename "$lib") is in Contents/Frameworks" "$(lipo -archs "$file")"
    otool -L "$file" > "$OUT/otool-$(basename "$lib").txt"
    ext="$(awk '/^[[:space:]]/ { print $1 }' "$OUT/otool-$(basename "$lib").txt" | grep -vE '^(/usr/lib/|/System/|@executable_path/\.\./Frameworks/)' | sort -u | tr '\n' ' ')"
    expect_eq "bundle: $(basename "$lib") loads nothing outside macOS and the bundle" "$ext" ""
    expect_eq "bundle: $(basename "$lib") architectures" "$(lipo -archs "$file" | tr ' ' '\n' | sort | tr '\n' ' ')" "arm64 x86_64 "
  else
    fail "bundle: $(basename "$lib") is in Contents/Frameworks"
  fi
done
ls "$APP/Contents/Resources/licenses" > "$OUT/bundled-licenses.txt" 2>/dev/null
if [[ -d $APP/Contents/Frameworks ]]; then
  grep -q 'COPYING' "$OUT/bundled-licenses.txt" && pass "bundle: licence of the bundled libraries" "$(tr '\n' ' ' < "$OUT/bundled-licenses.txt")" || fail "bundle: licence of the bundled libraries"
fi
[[ -s $APP/Contents/Resources/licenses/OpenSSL-LICENSE.txt ]] && pass "bundle: licence of the built-in OpenSSL" || fail "bundle: licence of the built-in OpenSSL"
for arch in arm64 x86_64; do
  minos="$(vtool -arch "$arch" -show-build "$BIN" 2>/dev/null | awk '$1 == "minos" { print $2 }' | head -1)"
  [[ -z $minos ]] && minos="$(otool -arch "$arch" -l "$BIN" | awk '/LC_VERSION_MIN_MACOSX/ { f = 1 } f && $1 == "version" { print $2; exit }')"
  info "binary: minimum macOS ($arch)" "$minos"
  if [[ -n $minos ]] && python3 -c "import sys; v=tuple(int(x) for x in sys.argv[1].split('.')[:2]); sys.exit(0 if v <= (11, 0) else 1)" "$minos"; then
    pass "binary: $arch runs on LSMinimumSystemVersion 11.0" "minos $minos"
  else
    fail "binary: $arch runs on LSMinimumSystemVersion 11.0" "minos $minos"
  fi
done

# --- 5. signature and Gatekeeper -------------------------------------------------
check "codesign: verify --deep --strict (installed)" codesign --verify --deep --strict --verbose=2 "$APP"
codesign -dv --verbose=4 "$APP" > "$OUT/codesign.txt" 2>&1
grep -q 'Signature=adhoc' "$OUT/codesign.txt" && pass "codesign: ad-hoc signature (no Developer ID in this run)" || info "codesign: signature" "$(grep -E 'Signature|Authority|TeamIdentifier' "$OUT/codesign.txt" | tr '\n' ' ')"
expect_eq "codesign: identifier" "$(awk -F= '/^Identifier=/ { print $2 }' "$OUT/codesign.txt")" "dev.rustphp.RustPHP"
spctl -a -vv "$APP" > "$OUT/spctl.txt" 2>&1
info "gatekeeper: spctl -a (rejection expected without Developer ID + notarization)" "$(tr '\n' ' ' < "$OUT/spctl.txt")"
xcrun stapler validate "$APP" > "$OUT/stapler.txt" 2>&1
info "notarization: stapler validate (no ticket expected)" "$(tail -1 "$OUT/stapler.txt")"

# --- 6. command-line launchers ---------------------------------------------------
LINKS="$(mktemp -d /tmp/rustphp-links.XXXXXX)"
ln -s "$APP/Contents/bin/rustphp" "$LINKS/rustphp"
ln -s "$APP/Contents/bin/pstorm" "$LINKS/pstorm"
for name in rustphp pstorm; do
  out="$("$LINKS/$name" --version 2>&1 | head -1)"
  [[ $out == *"$VERSION"* ]] && pass "launcher: $name --version through a PATH symlink" "$out" || fail "launcher: $name --version through a PATH symlink" "$out"
done
"$LINKS/rustphp" --verbose --version > "$OUT/version-verbose.txt" 2>&1
if ! arch -x86_64 /usr/bin/true 2>/dev/null; then
  softwareupdate --install-rosetta --agree-to-license >>"$OUT/commands.log" 2>&1
fi
out="$(arch -x86_64 "$BIN" --version 2>&1 | head -1)"
[[ $out == *"$VERSION"* ]] && pass "binary: x86_64 slice runs (Rosetta)" "$out" || fail "binary: x86_64 slice runs (Rosetta)" "$out"
out="$(arch -arm64 "$BIN" --version 2>&1 | head -1)"
[[ $out == *"$VERSION"* ]] && pass "binary: arm64 slice runs" "$out" || fail "binary: arm64 slice runs" "$out"

# --- 7. Launch Services: document types ------------------------------------------
LSREGISTER=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
"$LSREGISTER" -f "$APP" >>"$OUT/commands.log" 2>&1
DOCS="$(mktemp -d /tmp/rustphp-docs.XXXXXX)"
printf '<?php\necho "hello";\n' > "$DOCS/sample.php"
printf '<?php\necho "second";\n' > "$DOCS/second.php"
cp "$DOCS/sample.php" "$DOCS/view.phtml"
cp "$DOCS/sample.php" "$DOCS/welcome.blade.php"
printf '{{ name }}\n' > "$DOCS/page.twig"
printf '{"name": "acme/demo"}\n' > "$DOCS/composer.json"
sleep 3
for file in sample.php view.phtml welcome.blade.php page.twig composer.json; do
  apps="$(osascript -l JavaScript "$HERE/apps_for_file.js" "$DOCS/$file" 2>>"$OUT/commands.log")"
  echo "$file: $apps" >> "$OUT/open-with.txt"
  [[ $apps == *"/Applications/RustPHP.app"* ]] && pass "open with: RustPHP is offered for $file" || fail "open with: RustPHP is offered for $file" "$apps"
done

# --- 8. the IDE renders (its own frame capture) -----------------------------------
SMOKE="$OUT/smoke"; mkdir -p "$SMOKE"
(
  cd "$DOCS" && RUSTPHP_TRUST_ALL=1 RUSTPHP_CONFIG_DIR="$SMOKE/config" RUSTPHP_SYSTEM_DIR="$SMOKE/system" \
    RUSTPHP_SMOKE_DELAY=8 "$BIN" "$DOCS" --open-file "$DOCS/sample.php" --screenshot "$OUT/ide-frame.png" \
    > "$OUT/ide-frame.log" 2>&1 &
  pid=$!
  for _ in $(seq 1 90); do kill -0 "$pid" 2>/dev/null || break; sleep 1; done
  if kill -0 "$pid" 2>/dev/null; then kill -9 "$pid"; echo "killed after 90 s" >> "$OUT/ide-frame.log"; fi
)
[[ -s $OUT/ide-frame.png ]] && pass "ide: renders a frame and closes itself" "$(sips -g pixelWidth -g pixelHeight "$OUT/ide-frame.png" | awk '/pixel/ { printf "%s ", $2 }')" || fail "ide: renders a frame and closes itself" "$(tail -3 "$OUT/ide-frame.log" | tr '\n' ' ')"
cp "$SMOKE/system/log/rustphp.log" "$OUT/ide-frame-rustphp.log" 2>/dev/null

# --- 9. launch from Finder's side: open the bundle, then a document ---------------
open -n "$APP" --env RUSTPHP_TRUST_ALL=1 --args "$DOCS" >>"$OUT/commands.log" 2>&1 && pass "launch: open RustPHP.app" || fail "launch: open RustPHP.app"
sleep 25
shot "launch-screen.png"
PID="$(pgrep -f "$APP/Contents/MacOS/rustphp" | head -1)"
[[ -n $PID ]] && pass "launch: the app is running after 25 s" "pid $PID" || fail "launch: the app is running after 25 s"
windows="$(osascript -l JavaScript "$HERE/windows_of.js" "${PID:-0}" 2>>"$OUT/commands.log")"
echo "$windows" > "$OUT/launch-windows.txt"
[[ $windows == *"x"* ]] && pass "launch: the app has an on-screen window" "$windows" || fail "launch: the app has an on-screen window" "$windows"
# A document opened the way Finder's Open With does (an "open documents" Apple Event to
# the running app).
open -a "$APP" "$DOCS/second.php" >>"$OUT/commands.log" 2>&1 && pass "open document: open -a RustPHP second.php" || fail "open document: open -a RustPHP second.php"
sleep 10
shot "open-document-screen.png"
# The running instance takes the document: the first process is still there and no second
# window appeared (helper processes of the IDE share its executable path, so they are
# listed for the record, not counted). The opened tab is checked on the screenshot.
ps -axo pid,ppid,command | grep "[C]ontents/MacOS/rustphp" > "$OUT/open-document-processes.txt"
kill -0 "${PID:-0}" 2>/dev/null && pass "open document: the first instance is still running" || fail "open document: the first instance is still running"
others="$(awk -v pid="${PID:-0}" '$1 != pid && $2 != pid { n++ } END { print n + 0 }' "$OUT/open-document-processes.txt")"
expect_eq "open document: no second instance (processes that are not the first one or its children)" "$others" "0"
windows="$(osascript -l JavaScript "$HERE/windows_of.js" "${PID:-0}" 2>>"$OUT/commands.log")"
expect_eq "open document: still one window" "$(echo "$windows" | wc -w | tr -d ' ')" "1"
if [[ -n $PID ]]; then
  kill -TERM "$PID" 2>/dev/null
  for _ in $(seq 1 20); do kill -0 "$PID" 2>/dev/null || break; sleep 1; done
  if kill -0 "$PID" 2>/dev/null; then fail "launch: the app ends on SIGTERM"; kill -9 "$PID"; else pass "launch: the app ends on SIGTERM"; fi
fi
ls "$HOME/Library/Logs/DiagnosticReports" 2>/dev/null | grep -i rustphp > "$OUT/crash-reports.txt"
expect_eq "launch: no crash report" "$(wc -l < "$OUT/crash-reports.txt" | tr -d ' ')" "0"

# --- 10. Web Browsers and Preview --------------------------------------------------
# The runner's Chrome, Firefox and Edge come from Homebrew casks and still carry the
# download quarantine: their first start waits in Gatekeeper's "downloaded from the
# Internet" dialog. Confirm it once, as a user would (Safari is part of macOS).
for app in "Google Chrome" Firefox "Microsoft Edge"; do
  [[ -d /Applications/$app.app ]] && sudo -n xattr -dr com.apple.quarantine "/Applications/$app.app" >>"$OUT/commands.log" 2>&1
done
"$PROBE" --work "$OUT/host-probe" --host-probe > "$OUT/host-probe.json" 2> "$OUT/host-probe.log"
cp "$OUT/host-probe/host-probe-screen.png" "$OUT/host-probe-screen.png" 2>/dev/null
"$PROBE" --work "$OUT/browsers" --gui "$BIN" > "$OUT/browsers.json" 2> "$OUT/browsers.log"
shot "after-browsers-screen.png"
cp "$OUT/browsers/embedded-screen.png" "$OUT/embedded-screen.png" 2>/dev/null
cp "$OUT/browsers/embedded-ide-screenshot.png" "$OUT/embedded-ide-frame.png" 2>/dev/null
python3 "$HERE/check_preview.py" "$OUT/host-probe.json" "$OUT/browsers.json" 2>&1 | while IFS=$'\t' read -r status name detail; do
  printf '%s\t%s\t%s\n' "$status" "$name" "$detail" | tee -a "$RESULTS"
done
rm -rf "$OUT/host-probe" "$OUT/browsers/profile-"* 2>/dev/null

echo
echo "PASS $(grep -c '^PASS' "$RESULTS")  FAIL $(grep -c '^FAIL' "$RESULTS")  INFO $(grep -c '^INFO' "$RESULTS")"
grep -q '^FAIL' "$RESULTS" && exit 1
exit 0
