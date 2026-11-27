# AppImage acceptance (roadmap row 808), 2026-11-27

Built from main 9ed2e03a (packaging fix on branch verify/appimage) on WSL2 Ubuntu 24.04, glibc 2.39.

## Tool

- appimagetool `continuous` (published 2026-11-06) from the official GitHub release
  (github.com/AppImage/appimagetool), `appimagetool-x86_64.AppImage`, 15,133,176 bytes, sha256
  `e8c1169c4af66c3184d7ee110713d4be04befe671fa358e2c1591ee840553b03` — matches the digest GitHub publishes for the
  asset. Kept in `~/.local/share/rustphp-tools/appimage/`; used via `APPIMAGETOOL=…` (runs with
  `APPIMAGE_EXTRACT_AND_RUN=1`, no FUSE). appimagetool fetches the type-2 runtime itself.

## Build

- `cargo build --locked --release -p rustphp --features native-web-preview` (via /tmp/rustpy-work/cargo.sh):
  succeeds in 6m10s; one warning (unused `HasWindowHandle` import in web_preview_host.rs, only with
  native-web-preview) — removed on this branch (`cargo check -p rustphp-ui --features native-web-preview` clean).
- `packaging/linux/build-appimage.sh --no-build --out <tmp>`: AppDir with AppRun, rustphp.desktop, rustphp.svg,
  .DirIcon, usr/bin/{rustphp,pstorm}, icons 16–512 + scalable, metainfo, packaged notices; binary stripped
  (`strip --strip-debug`).
- Output `RustPHP-0.1.0-x86_64.AppImage`: 56,207,864 bytes, sha256
  `b03de64baf0f079bc126c49afe1a383b1f067e5bff4436647b375eb8396f3f4a` (with the MIME fix; binary from 9ed2e03a).
  Deleted after recording.

## Fixed

- The AppImage did not ship the MIME package although its desktop file names `text/x-blade`, `text/x-twig` and
  `application/x-composer-json` (types the system database lacks); deb, rpm, tar, Snap and Flatpak all ship
  `rustphp-mime.xml`. build-appimage.sh now installs it as `usr/share/mime/packages/rustphp.xml`.

## Contents

- `desktop-file-validate rustphp.desktop`: passes; `Exec=rustphp %F`, `Icon=rustphp`, `StartupWMClass=rustphp`,
  `MimeType=application/x-php;text/x-blade;text/x-twig;application/x-composer-json;`, Welcome action.
- `appstreamcli validate --no-net` on usr/share/metainfo/dev.rustphp.RustPHP.metainfo.xml: success (1 pedantic note);
  launchable `rustphp.desktop` matches the AppDir's desktop file.
- usr/share/doc/rustphp/THIRD-PARTY-NOTICES.txt (225,548 bytes): tracked notices + DejaVu licence + the stubs
  archive's LICENSE and THIRD_PARTY_REVISION.
- Host libraries (not bundled, as the script documents): libwebkit2gtk-4.1, libgtk-3, libodbc.so.2 resolve on
  Ubuntu 24.04.

## Run (headless)

`RustPHP-0.1.0-x86_64.AppImage --appimage-extract-and-run <proj> --open-file src/Greeter.php --screenshot …` on a private
Xvfb (:88, 1400×900) with `WAYLAND_DISPLAY` and `DBUS_SESSION_BUS_ADDRESS` unset, a private `dbus-run-session` and
`XDG_RUNTIME_DIR`, `TMPDIR` (extraction) and `RUSTPHP_CONFIG_DIR` under the work dir:
- X11 backend (winit x11 log lines); screenshot inspected: full IDE, PHP highlighting in DejaVu Sans Mono,
  `src` as Sources Root `App\`, breadcrumbs, PHP 8.5 language level, 0 findings. "No PHP interpreter" is the
  normal label until a project interpreter is chosen (php_status.rs), not a packaging issue.
- X11 `WM_CLASS` = `"", "rustphp"` (class matches `StartupWMClass`), `_NET_WM_NAME` = `proj – …/Greeter.php – RustPHP`.

## Not covered

FUSE mounting (only extract-and-run), desktop integration via appimaged/AppImageLauncher, older-glibc
distributions (no libraries bundled; needs glibc ≥ 2.39 as built here), aarch64.
