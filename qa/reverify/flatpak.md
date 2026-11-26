# Flatpak acceptance (roadmap row 808), 2026-11-26

Built from main e7ce87b7 with `packaging/linux/flatpak/build-flatpak.sh --bundle --jobs=12 --disable-rofiles-fuse`
(`CARGO_TARGET_DIR=/tmp/rustpy-work/tmp/flatpak-f`, `taskset -c 12-23`, `nice -n 10`), WSL2 Ubuntu 24.04, Flatpak 1.14.6.

## Build

- Runtimes installed for the user from Flathub by `--install-deps-from=flathub`: org.gnome.Sdk//49 (2.3 GB),
  org.gnome.Platform//49 (1.1 GB), org.freedesktop.Sdk.Extension.rust-stable//25.08 (2.0 GB, rust 1.98.1),
  org.freedesktop.Platform.GL.default//25.08 and //25.08-extra (462 MB each), org.freedesktop.Platform.codecs-extra (43 MB),
  plus the Sdk/Platform locale extensions.
- `cargo-sources.json` generated from Cargo.lock (flatpak-cargo-generator via uv); the offline `cargo fetch` and
  `cargo build --release --locked -p rustphp --features native-web-preview` succeed inside the sandbox (single PCRE2
  via libgit2 links under release LTO).
- unixODBC module builds; `/app/bin/rustphp` links `libodbc.so.2` from `/app/lib`.
- Output: app 141.4 MB installed; bundle `RustPHP-0.1.0-x86_64.flatpak` 37,564,200 bytes,
  sha256 `c40930349d3caefd29519e66dd7111b4bd6380509812f32279d30246727fa1d3`; local repo 262 MB, build state 602 MB,
  build-dir 472 MB (all deleted afterwards).

## Exports and metadata

- `desktop-file-validate` passes on the exported `dev.rustphp.RustPHP.desktop`; `Exec` uses `--file-forwarding … @@ %F @@`,
  `Icon=dev.rustphp.RustPHP`, `StartupWMClass=dev.rustphp.RustPHP`,
  `MimeType=application/x-php;text/x-blade;text/x-twig;application/x-composer-json;`.
- `appstreamcli validate --no-net` on the exported metainfo: success (1 pedantic note).
- Icons exported at 16–512 px plus scalable SVG under the app id.
- MIME (exported package + freedesktop.org.xml in a private database, `gio info`): `.php`, `.phtml` → application/x-php,
  `.blade.php` → text/x-blade, `.twig` → text/x-twig, `composer.json` → application/x-composer-json.

## Sandbox permissions

`flatpak info --show-permissions`: shared=network;ipc; sockets=x11;wayland;fallback-x11; devices=dri; filesystems=host;
session bus talk org.freedesktop.Flatpak. Matches the manifest's documented intent (edit projects anywhere, network for
Packagist/updates/Git, host PHP via `flatpak-spawn --host`). Notes:
- `--filesystem=host` does not expose `/root` when Flatpak runs as root (the sandbox gets a private `/root`); for normal
  users `/home/<user>` is visible. The acceptance project therefore lived under `/home`.
- No PHP interpreter inside the sandbox (status bar "No PHP interpreter"), as documented in the manifest.

## Run (headless)

`flatpak run --nosocket=wayland --unset-env=WAYLAND_DISPLAY` on a private Xvfb display (1400×900) with a private
`dbus-run-session`, `RUSTPHP_CONFIG_DIR` under the test project, PSR-4 project with `src/Greeter.php`:
- Screenshot inspected: full IDE renders; PHP highlighting (DejaVu Sans Mono), `src` shown as Sources Root `App\`,
  breadcrumbs, PHP 8.5 language level, 0 findings; PHP index 571 files / 34,034 symbols from the bundled stubs in 83 ms.
- X11 `WM_CLASS` = `"", "dev.rustphp.RustPHP"` (class matches `StartupWMClass`; the empty instance comes from
  egui-winit's `with_name(app_id, "")`, same for native builds).
- Packaged `/app/share/doc/rustphp/THIRD-PARTY-NOTICES.txt` (225,548 bytes) contains the tracked notices, the DejaVu
  licence, and the stubs archive's LICENSE (with its copyright line) and THIRD_PARTY_REVISION.

Caveat for future runs: the manifest grants `--socket=wayland`, and winit prefers Wayland whenever `WAYLAND_DISPLAY`
is set (WSLg sets it), so headless checks must pass `--nosocket=wayland --unset-env=WAYLAND_DISPLAY` (and run with
`WAYLAND_DISPLAY` unset); `WINIT_UNIX_BACKEND` no longer forces X11.

## Not covered

Real GNOME/KDE desktop integration (launcher, file-manager "Open with"), Wayland rendering inside a real compositor,
host-PHP wrapper via `flatpak-spawn --host`, Flathub submission (needs a `git` source and AppStream screenshots).

## Tidy-up

Uninstalled the app and every runtime/extension installed for the build (about 6.9 GB including the app), deleted the
build state, build-dir, local repo, bundle and generated cargo-sources.json.
