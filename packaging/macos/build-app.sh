#!/usr/bin/env bash
# Builds RustPHP.app from the release binary and packs it into a .dmg (run on macOS).
#
# Usage: packaging/macos/build-app.sh [--no-build] [--universal] [--no-dmg] [--icon FILE] [--out DIR]
#   --no-build   package existing release binaries instead of running cargo build first
#   --universal  one arm64 + x86_64 binary (lipo); needs both Rust targets:
#                rustup target add aarch64-apple-darwin x86_64-apple-darwin
#   --no-dmg     stop after RustPHP.app
#   --icon FILE  use this .icns instead of the committed packaging/macos/rustphp.icns
#   --out DIR    output directory (default: <target dir>/macos)
#
# Output: DIR/RustPHP.app and DIR/RustPHP-<version>-<arch>.dmg (arch: arm64, x86_64, universal).
#
# The bundle holds Contents/MacOS/rustphp, Contents/bin/rustphp and Contents/bin/pstorm
# (command-line launcher scripts to link onto PATH; pstorm is the common PHP-IDE launcher name),
# Contents/PkgInfo, Contents/Info.plist (bundle id, version from Cargo.toml,
# CFBundleIconFile=rustphp, document types for .php, .phtml, .blade.php, .twig and
# composer.json so that Finder's "Open With" lists RustPHP) and
# Contents/Frameworks (every non-system library the binary loads, such as the unixODBC
# driver manager, so the app starts on a Mac without Homebrew) and
# Contents/Resources/rustphp.icns: the committed packaging/macos/rustphp.icns (rendered by
# packaging/generate-icons.py), or else rendered from the SVG with rsvg-convert, magick or
# qlmanage plus sips and iconutil.
#
# The .dmg comes from create-dmg (`brew install create-dmg`: Finder layout with an
# Applications drop link; it scripts Finder unless CI is set) or else from hdiutil.
#
# Environment:
#   CARGO_TARGET_DIR   where cargo puts the binaries (default: target)
#   BUNDLE_ID          CFBundleIdentifier (default: dev.rustphp.RustPHP)
#   CODESIGN_IDENTITY  "Developer ID Application: ..." signs the app (hardened runtime) and
#                      the .dmg; without it the app is ad-hoc signed
#   RUSTPHP_MACOS_DYLIB_DIR  output of packaging/macos/build-unixodbc.sh: its libraries are
#                      bundled in Contents/Frameworks (with their licences) instead of the
#                      ones at the paths recorded by the linker (Homebrew)
#   NOTARY_PROFILE     `xcrun notarytool store-credentials` profile; notarizes and staples
#                      the .dmg (needs CODESIGN_IDENTITY)
set -euo pipefail

usage() { sed -n '2,/^set -euo pipefail$/{/^set /d;s/^# \{0,1\}//;p;}' "$0"; }
die() { echo "build-app: $*" >&2; exit 1; }

BUILD=1
UNIVERSAL=0
DMG=1
ICON=""
OUT=""
while (($#)); do
  case "$1" in
    --no-build) BUILD=0 ;;
    --universal) UNIVERSAL=1 ;;
    --no-dmg) DMG=0 ;;
    --icon) (($# >= 2)) || die "--icon needs a file"; ICON="$2"; shift ;;
    --icon=*) ICON="${1#--icon=}" ;;
    --out) (($# >= 2)) || die "--out needs a directory"; OUT="$2"; shift ;;
    --out=*) OUT="${1#--out=}" ;;
    -h|--help) usage; exit 0 ;;
    *) echo "build-app: unknown option: $1 (see --help)" >&2; exit 2 ;;
  esac
  shift
done
if [[ -n $ICON ]]; then
  [[ -f $ICON ]] || die "icon not found: $ICON"
  ICON="$(cd -- "$(dirname -- "$ICON")" && pwd)/$(basename -- "$ICON")"
fi
if [[ -n $OUT ]]; then
  mkdir -p -- "$OUT"
  OUT="$(cd -- "$OUT" && pwd)"
fi

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT"

TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
OUT="${OUT:-$TARGET_DIR/macos}"
BUNDLE_ID="${BUNDLE_ID:-dev.rustphp.RustPHP}"
[[ $BUNDLE_ID =~ ^[A-Za-z0-9.-]+$ ]] || die "BUNDLE_ID may only contain letters, digits, '.' and '-'"
if [[ -n ${NOTARY_PROFILE:-} && -z ${CODESIGN_IDENTITY:-} ]]; then
  die "NOTARY_PROFILE needs CODESIGN_IDENTITY (notarization requires a Developer ID signature)"
fi
if [[ -n ${NOTARY_PROFILE:-} ]]; then
  ((DMG)) || die "NOTARY_PROFILE requires a disk image; remove --no-dmg"
  [[ $CODESIGN_IDENTITY != - ]] || die "notarization requires a Developer ID signature"
  command -v xcrun >/dev/null || die "notarization requires xcrun"
fi
if [[ -n ${CODESIGN_IDENTITY:-} ]]; then
  command -v codesign >/dev/null || die "CODESIGN_IDENTITY requires codesign"
fi
VERSION="$(awk -F'"' '/^\[/ { section = $0 } section == "[workspace.package]" && $1 ~ /^version *= *$/ { print $2; exit }' Cargo.toml)"
[[ -n $VERSION ]] || die "cannot read the [workspace.package] version from Cargo.toml"
# Both Apple version fields use the numeric SemVer core, never "-beta.1" / "+build".
BUNDLE_VERSION="${VERSION%%[-+]*}"
[[ $BUNDLE_VERSION =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "bundle version must have three numeric components: $VERSION"
SVG="$ROOT/packaging/linux/rustphp.svg"
APP="$OUT/RustPHP.app"
mkdir -p -- "$OUT"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/rustphp-app.XXXXXX")"
trap 'rm -rf -- "$WORK"' EXIT

# --- 1. binary --------------------------------------------------------------
if ((UNIVERSAL)); then
  if ((BUILD)); then
    cargo build --locked --release -p rustphp --features "${RUSTPHP_RELEASE_FEATURES-native-web-preview}" --target aarch64-apple-darwin
    cargo build --locked --release -p rustphp --features "${RUSTPHP_RELEASE_FEATURES-native-web-preview}" --target x86_64-apple-darwin
  fi
  command -v lipo >/dev/null 2>&1 || die "lipo not found (Xcode command line tools)"
  BIN="$WORK/rustphp"
  lipo -create -output "$BIN" \
    "$TARGET_DIR/aarch64-apple-darwin/release/rustphp" \
    "$TARGET_DIR/x86_64-apple-darwin/release/rustphp"
  lipo "$BIN" -verify_arch arm64 x86_64 || die "lipo did not produce an arm64 + x86_64 binary"
  echo "Universal binary: $(lipo -archs "$BIN")"
  ARCH=universal
else
  if ((BUILD)); then
    cargo build --locked --release -p rustphp --features "${RUSTPHP_RELEASE_FEATURES-native-web-preview}"
  fi
  BIN="$TARGET_DIR/release/rustphp"
  ARCH="$(uname -m)"
fi
[[ -x $BIN ]] || die "release binary not found: $BIN (run without --no-build)"

# --- 2. bundle --------------------------------------------------------------
rm -rf -- "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/rustphp"
python3 packaging/update-notices.py --packaged "$APP/Contents/Resources/THIRD-PARTY-NOTICES.txt" >/dev/null
chmod 755 "$APP/Contents/MacOS/rustphp"
printf 'APPL????' > "$APP/Contents/PkgInfo"
# Command-line launcher, like the scripts in rustphp.app/Contents/bin: link it onto PATH
# (ln -s /Applications/RustPHP.app/Contents/bin/rustphp /usr/local/bin/rustphp). It runs the
# app's binary with the terminal's environment, so `rustphp .` opens the current folder and
# finds PHP and Composer on the shell's PATH.
mkdir -p "$APP/Contents/bin"
cat > "$APP/Contents/bin/rustphp" <<'LAUNCHER'
#!/bin/sh
# rustphp: command-line launcher of RustPHP.app. Usage: rustphp [options] [folder | file]
# Runs Contents/MacOS/rustphp of the bundle this script is in (symlinks are followed).
self="$0"
while [ -L "$self" ]; do
  link="$(readlink "$self")"
  case "$link" in
    /*) self="$link" ;;
    *) self="$(dirname "$self")/$link" ;;
  esac
done
contents="$(cd "$(dirname "$self")/.." && pwd -P)"
exec "$contents/MacOS/rustphp" "$@"
LAUNCHER
chmod 755 "$APP/Contents/bin/rustphp"
cp "$APP/Contents/bin/rustphp" "$APP/Contents/bin/pstorm"

# --- 2b. bundled dynamic libraries -------------------------------------------
# Every library outside macOS itself that the binary (or a bundled library) loads is copied
# into Contents/Frameworks and loaded from there, so the app does not need Homebrew on the
# user's Mac. Libraries are searched in RUSTPHP_MACOS_DYLIB_DIR/lib (the output of
# build-unixodbc.sh, whose licenses folder is bundled too), then at their recorded path.
external_dylibs() { # $1: Mach-O file; prints the non-system libraries it loads
  otool -L "$1" | awk '/^[[:space:]]/ { print $1 }' | sort -u | while IFS= read -r dep; do
    case "$dep" in
      /usr/lib/*|/System/*|@executable_path/*) ;;
      *) [[ $(basename -- "$dep") == "$(basename -- "$1")" ]] || echo "$dep" ;;
    esac
  done
}
bundle_dylibs() {
  local frameworks="$APP/Contents/Frameworks" queue=("$APP/Contents/MacOS/rustphp") file dep name source want
  want="$(lipo -archs "$APP/Contents/MacOS/rustphp")"
  while ((${#queue[@]})); do
    file="${queue[0]}"; queue=("${queue[@]:1}")
    while IFS= read -r dep; do
      [[ -n $dep ]] || continue
      name="$(basename -- "$dep")"
      if [[ ! -f $frameworks/$name ]]; then
        source=""
        if [[ -n ${RUSTPHP_MACOS_DYLIB_DIR:-} && -f $RUSTPHP_MACOS_DYLIB_DIR/lib/$name ]]; then
          source="$RUSTPHP_MACOS_DYLIB_DIR/lib/$name"
        elif [[ $dep == /* && -f $dep ]]; then
          source="$dep"
          echo "build-app: note: bundling $dep (not from RUSTPHP_MACOS_DYLIB_DIR; add its licence yourself)" >&2
        else
          die "cannot find $dep (loaded by $(basename -- "$file")); set RUSTPHP_MACOS_DYLIB_DIR"
        fi
        for arch in $want; do
          lipo "$source" -verify_arch "$arch" 2>/dev/null \
            || die "$source has no $arch code (the binary is: $want); build it with packaging/macos/build-unixodbc.sh --universal"
        done
        mkdir -p "$frameworks"
        cp -L "$source" "$frameworks/$name"
        chmod 644 "$frameworks/$name"
        install_name_tool -id "@executable_path/../Frameworks/$name" "$frameworks/$name"
        queue+=("$frameworks/$name")
      fi
      install_name_tool -change "$dep" "@executable_path/../Frameworks/$name" "$file"
    done < <(external_dylibs "$file")
  done
  if [[ -d $frameworks ]]; then
    echo "Bundled libraries: $(ls "$frameworks" | tr '\n' ' ')"
    if [[ -n ${RUSTPHP_MACOS_DYLIB_DIR:-} && -d $RUSTPHP_MACOS_DYLIB_DIR/licenses ]]; then
      mkdir -p "$APP/Contents/Resources/licenses"
      cp "$RUSTPHP_MACOS_DYLIB_DIR"/licenses/* "$APP/Contents/Resources/licenses/"
    fi
  fi
}
if command -v otool >/dev/null 2>&1 && command -v install_name_tool >/dev/null 2>&1; then
  bundle_dylibs
  # OpenSSL is built into the macOS binary (git2's vendored-openssl): ship its licence.
  if [[ ! -f $APP/Contents/Resources/licenses/OpenSSL-LICENSE.txt ]]; then
    for licence in "${CARGO_HOME:-$HOME/.cargo}"/registry/src/*/openssl-src-*/openssl/LICENSE.txt; do
      if [[ -f $licence ]]; then
        mkdir -p "$APP/Contents/Resources/licenses"
        cp "$licence" "$APP/Contents/Resources/licenses/OpenSSL-LICENSE.txt"
      fi
    done
  fi
  [[ -f $APP/Contents/Resources/licenses/OpenSSL-LICENSE.txt ]] \
    || echo "build-app: note: OpenSSL licence not found in the cargo registry; add Contents/Resources/licenses/OpenSSL-LICENSE.txt" >&2
else
  echo "build-app: note: otool/install_name_tool not found (not macOS?); libraries are not bundled" >&2
fi

# --- 3. icon ----------------------------------------------------------------
make_icns() { # $1: output .icns
  local png="$WORK/icon-1024.png" iconset="$WORK/rustphp.iconset" size
  if command -v rsvg-convert >/dev/null 2>&1; then
    rsvg-convert -w 1024 -h 1024 -o "$png" "$SVG" || return 1
  elif command -v magick >/dev/null 2>&1; then
    magick -background none -density 384 "$SVG" -resize 1024x1024 "$png" || return 1
  elif command -v qlmanage >/dev/null 2>&1; then
    qlmanage -t -s 1024 -o "$WORK" "$SVG" >/dev/null 2>&1 || return 1
    mv -f "$WORK/rustphp.svg.png" "$png" || return 1
  else
    return 1
  fi
  { command -v sips && command -v iconutil; } >/dev/null 2>&1 || return 1
  mkdir -p "$iconset" || return 1
  for size in 16 32 128 256 512; do
    sips -z "$size" "$size" "$png" --out "$iconset/icon_${size}x${size}.png" >/dev/null || return 1
    sips -z $((size * 2)) $((size * 2)) "$png" --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null || return 1
  done
  iconutil -c icns "$iconset" -o "$1"
}
if [[ -n $ICON ]]; then
  cp "$ICON" "$APP/Contents/Resources/rustphp.icns"
elif [[ -f $ROOT/packaging/macos/rustphp.icns ]]; then
  cp "$ROOT/packaging/macos/rustphp.icns" "$APP/Contents/Resources/rustphp.icns"
elif ! make_icns "$APP/Contents/Resources/rustphp.icns"; then
  rm -f -- "$APP/Contents/Resources/rustphp.icns"
  cp "$SVG" "$APP/Contents/Resources/rustphp.svg"
  echo "build-app: note: cannot render rustphp.icns here (needs sips and iconutil); stored rustphp.svg as a placeholder" >&2
fi

# --- 4. Info.plist ----------------------------------------------------------
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleDevelopmentRegion</key>
	<string>en</string>
	<key>CFBundleDisplayName</key>
	<string>RustPHP</string>
	<key>CFBundleExecutable</key>
	<string>rustphp</string>
	<key>CFBundleIconFile</key>
	<string>rustphp</string>
	<key>CFBundleIdentifier</key>
	<string>${BUNDLE_ID}</string>
	<key>CFBundleInfoDictionaryVersion</key>
	<string>6.0</string>
	<key>CFBundleName</key>
	<string>RustPHP</string>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>CFBundleShortVersionString</key>
	<string>${BUNDLE_VERSION}</string>
	<key>CFBundleVersion</key>
	<string>${BUNDLE_VERSION}</string>
	<key>LSApplicationCategoryType</key>
	<string>public.app-category.developer-tools</string>
	<key>LSMinimumSystemVersion</key>
	<string>11.0</string>
	<key>NSHighResolutionCapable</key>
	<true/>
	<key>NSSupportsAutomaticGraphicsSwitching</key>
	<true/>
	<key>NSHumanReadableCopyright</key>
	<string>Copyright 2026 RustPHP contributors. Apache License 2.0.</string>
	<key>CFBundleDocumentTypes</key>
	<array>
		<dict>
			<key>CFBundleTypeName</key>
			<string>PHP Source</string>
			<key>CFBundleTypeRole</key>
			<string>Editor</string>
			<key>LSHandlerRank</key>
			<string>Alternate</string>
			<key>LSItemContentTypes</key>
			<array>
				<string>public.php-script</string>
				<string>dev.rustphp.phtml</string>
			</array>
		</dict>
		<dict>
			<key>CFBundleTypeName</key>
			<string>Twig Template</string>
			<key>CFBundleTypeRole</key>
			<string>Editor</string>
			<key>LSHandlerRank</key>
			<string>Alternate</string>
			<key>LSItemContentTypes</key>
			<array>
				<string>dev.rustphp.twig</string>
			</array>
		</dict>
		<dict>
			<!-- composer.json: macOS types files by extension only, so RustPHP is an
			     alternate editor for every JSON file. -->
			<key>CFBundleTypeName</key>
			<string>JSON (composer.json)</string>
			<key>CFBundleTypeRole</key>
			<string>Editor</string>
			<key>LSHandlerRank</key>
			<string>Alternate</string>
			<key>LSItemContentTypes</key>
			<array>
				<string>public.json</string>
			</array>
		</dict>
	</array>
	<key>UTImportedTypeDeclarations</key>
	<array>
		<dict>
			<key>UTTypeIdentifier</key>
			<string>dev.rustphp.phtml</string>
			<key>UTTypeDescription</key>
			<string>PHP Template</string>
			<key>UTTypeConformsTo</key>
			<array>
				<string>public.php-script</string>
			</array>
			<key>UTTypeTagSpecification</key>
			<dict>
				<key>public.filename-extension</key>
				<array>
					<string>phtml</string>
				</array>
			</dict>
		</dict>
		<dict>
			<key>UTTypeIdentifier</key>
			<string>dev.rustphp.twig</string>
			<key>UTTypeDescription</key>
			<string>Twig Template</string>
			<key>UTTypeConformsTo</key>
			<array>
				<string>public.plain-text</string>
			</array>
			<key>UTTypeTagSpecification</key>
			<dict>
				<key>public.filename-extension</key>
				<array>
					<string>twig</string>
				</array>
				<key>public.mime-type</key>
				<array>
					<string>text/x-twig</string>
				</array>
			</dict>
		</dict>
	</array>
</dict>
</plist>
PLIST
if command -v plutil >/dev/null 2>&1; then
  plutil -lint "$APP/Contents/Info.plist" >/dev/null
fi

# --- 5. signing -------------------------------------------------------------
if command -v codesign >/dev/null 2>&1; then
  # Nested code first: the bundled libraries were changed by install_name_tool.
  NESTED=()
  if [[ -d $APP/Contents/Frameworks ]]; then
    while IFS= read -r nested; do NESTED+=("$nested"); done < <(find "$APP/Contents/Frameworks" -type f -name '*.dylib')
  fi
  if [[ -n ${CODESIGN_IDENTITY:-} ]]; then
    for nested in ${NESTED[@]+"${NESTED[@]}"}; do
      codesign --force --options runtime --timestamp --sign "$CODESIGN_IDENTITY" "$nested"
    done
    codesign --force --options runtime --timestamp --sign "$CODESIGN_IDENTITY" "$APP"
    codesign --verify --deep --strict --verbose=2 "$APP"
  else
    # Ad-hoc signature: Apple Silicon refuses to run unsigned code.
    for nested in ${NESTED[@]+"${NESTED[@]}"}; do
      codesign --force --sign - "$nested"
    done
    codesign --force --sign - "$APP"
  fi
else
  echo "build-app: note: codesign not found (not macOS?); RustPHP.app is unsigned" >&2
fi
echo "App bundle: $APP"

# --- 6. disk image ----------------------------------------------------------
((DMG)) || exit 0
DMGFILE="$OUT/RustPHP-$VERSION-$ARCH.dmg"
STAGE="$WORK/dmg"
mkdir -p "$STAGE"
cp -R "$APP" "$STAGE/"
rm -f -- "$DMGFILE"
DMG_TOOL=""
if command -v create-dmg >/dev/null 2>&1; then
  case "$(create-dmg --help 2>&1 || true)" in
    *--app-drop-link*) DMG_TOOL=create-dmg ;; # create-dmg/create-dmg, not the npm package
  esac
fi
if [[ -z $DMG_TOOL ]] && command -v hdiutil >/dev/null 2>&1; then
  DMG_TOOL=hdiutil
fi
if [[ $DMG_TOOL == create-dmg ]]; then
  DMG_ARGS=(--volname RustPHP --window-size 560 340 --icon-size 96
    --icon RustPHP.app 140 160 --hide-extension RustPHP.app --app-drop-link 420 160)
  if [[ -f $APP/Contents/Resources/rustphp.icns ]]; then
    DMG_ARGS+=(--volicon "$APP/Contents/Resources/rustphp.icns")
  fi
  if [[ -n ${CI:-} ]]; then
    DMG_ARGS+=(--skip-jenkins) # no Finder scripting on headless runners
  fi
  create-dmg "${DMG_ARGS[@]}" "$DMGFILE" "$STAGE"
elif [[ $DMG_TOOL == hdiutil ]]; then
  ln -s /Applications "$STAGE/Applications"
  hdiutil create -volname RustPHP -srcfolder "$STAGE" -ov -format UDZO "$DMGFILE"
else
  [[ -z ${CODESIGN_IDENTITY:-} ]] || die "a signed disk image requires create-dmg or hdiutil"
  echo "build-app: note: neither create-dmg nor hdiutil found (not macOS?); skipping the .dmg" >&2
  exit 0
fi
if [[ -n ${CODESIGN_IDENTITY:-} ]]; then
  codesign --force --timestamp --sign "$CODESIGN_IDENTITY" "$DMGFILE"
  codesign --verify --strict --verbose=2 "$DMGFILE"
fi
if [[ -n ${NOTARY_PROFILE:-} ]]; then
  xcrun notarytool submit "$DMGFILE" --keychain-profile "$NOTARY_PROFILE" --wait
  xcrun stapler staple "$DMGFILE"
  xcrun stapler validate "$DMGFILE"
fi
echo "Disk image: $DMGFILE"
