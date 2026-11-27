# Snap acceptance (roadmap row 808), 2026-11-27 — stopped before the build

Host: WSL2 Ubuntu 24.04 (core24), snapd 2.78, snapcraft 9.2.2 (classic), no LXD/Multipass, so
`packaging/linux/build-snap.sh --destructive-mode` from a worktree of main 101b7cd0 with
`CARGO_TARGET_DIR=/tmp/rustpy-work/tmp/snap-f`.

## Fixed (branch verify/snap)

- `snapcraft.yaml` used `architectures:`, which snapcraft rejects for base core24
  ("'architectures' key is not supported for base 'core24'. Use 'platforms' key instead") — the Snap could not be
  built at all. Now `platforms: {amd64:, arm64:}`.
- `build-snap.sh` ran bare `snapcraft` (deprecated: "Use 'snapcraft pack' instead"); now `snapcraft pack`.
- `override-build` installed `target/release/rustphp`, but destructive mode keeps the host environment, so an
  inherited `CARGO_TARGET_DIR` puts the binary elsewhere; the build now passes `--target-dir target`.
- The manifest comment claimed compatibility from core22 (glibc 2.35); the base is core24 (glibc 2.39).
- Destructive mode and the host's Rust toolchains (see below): `build-snap.sh` now gives the rust plugin a private
  `RUSTUP_HOME`/`CARGO_HOME` under the target directory (`RUSTPHP_SNAP_HOST_RUSTUP=1` opts out). Not yet exercised.

## Why the build was stopped

Before the build: `apt-get -s install` of every build-package, the rust plugin's own packages (curl, gcc, git,
pkg-config, findutils) and the stage-package libodbc2 → 0 newly installed. snapcraft confirmed
"Requested build-packages already installed".

The rust plugin then decided the host has no Rust (its `rustc --version`/`cargo --version` check fails from inside
the snapcraft snap although `/root/.cargo/bin` has both), listed `plugin build snaps: {'rustup'}` and **installed the
rustup snap on the host** (classic, 1.29.3). Its pull step would next run `rustup update stable` and
`rustup default stable` against the host's `~/.rustup` (shared with another session). The build was stopped during
"Fetching stage-packages", before the pull commands ran; snapcraft had executed only `rustup dump-testament`.

Afterwards: `snap remove --purge rustup`; `rustup` is `/root/.cargo/bin/rustup` again; default
`stable-x86_64-unknown-linux-gnu`; toolchains unchanged (stable rustc 1.99.1 58cf8f9c3, nightly 1.101.0 48f4b0553,
1.95.0 59807616e; directory mtimes and settings.toml unchanged); staging/parts directories and this run's snapcraft
logs deleted; `~/snap` unchanged (176 KB).

## To finish

Needs a decision: let destructive mode install the rustup snap on the host again (it is removed afterwards) with the
new private RUSTUP_HOME/CARGO_HOME (downloads a stable toolchain into the target directory), or build in LXD/Multipass.
Then: `snap install --dangerous --classic`, headless run, desktop/MIME/icons/notices/pstorm checks, `snap remove --purge`.

## Build and acceptance, 2026-11-27 (branch verify/snap2, from main ac35e998)

Option 1 with extra isolation: `HOME=/tmp/rustpy-work/tmp/snap-f/home` for the whole snapcraft run, and
build-snap.sh's private `RUSTUP_HOME`/`CARGO_HOME` under `/tmp/rustpy-work/tmp/snap-f`.
`build-snap.sh --destructive-mode`, nice + taskset 0-23.

- Host changes: build-packages already installed (apt: 0 new; history unchanged); the rust plugin installed the
  `rustup` snap (allowed) and ran `rustup update stable` / `rustup default stable` — both went to the private
  RUSTUP_HOME (1.2 GB stable toolchain, private settings.toml); nothing else installed.
- Toolchains before/after (`rustup show`, `ls -la --time-style=+%F_%T /root/.rustup/toolchains`,
  `md5sum /root/.rustup/settings.toml` = 741cc137cc19951f416af68250e5d802, `rustc +stable/+nightly/+1.95.0 --version`
  = 1.99.1 58cf8f9c3 / 1.101.0-nightly 48f4b0553 / 1.95.0 59807616e, `snap list`): byte-identical (`diff` empty).
- Packaging bug found and fixed: the binary had no RPATH and classic snaps are not ELF-patched, so the staged
  libodbc2/libltdl7 were never used (`LD_DEBUG=libs`: /lib/x86_64-linux-gnu/libodbc.so.2) and the snap would not start
  on a host without libodbc2. The build now links only `rustphp` with
  `-Wl,--disable-new-dtags,-rpath,$ORIGIN/../usr/lib/$CRAFT_ARCH_TRIPLET_BUILD_FOR` (DT_RPATH also covers libodbc's
  libltdl); no LD_LIBRARY_PATH, which would leak into the PHP/Git/shell processes the IDE starts. After the fix:
  `RPATH [$ORIGIN/../usr/lib/x86_64-linux-gnu]`, libodbc.so.2 and libltdl.so.7 load from /snap/rustphp/x2/usr/lib.
- Also: the build printed "unused workspace dependency" for bitflags, egui_extras, insta, memchr and an unused
  `workspace.package.repository` (still the mangled `github.com/rustphp/rustphp`): deps removed, URL corrected to
  github.com/themuddfamily/rustphp and inherited by the `rustphp` crate (deb/rpm metadata).
- Output `rustphp_0.1.0_amd64.snap` 51,961,856 bytes, sha256
  `22cfb158df24fe9aab46c944a398e79a91f7f89ef25a8a9d85fe323053d727c9` (with the RPATH fix; the first build without it
  was `ea07a824788ad3e12dac223c159f5294ae94ab54fadaf71be683c712e71b551c`). Deleted after recording.

### Contents and install

- snap.yaml: base core24, classic, grade stable, version 0.1.0, apps `rustphp` (common-id dev.rustphp.RustPHP) and
  `pstorm` → `/snap/bin/rustphp` and `/snap/bin/rustphp.pstorm`; both print `RustPHP 0.1.0`.
- Contents: bin/rustphp (stripped), usr/share/applications/rustphp.desktop, icons 16–512 + scalable, meta/gui/icon.svg,
  usr/share/mime/packages/rustphp.xml, usr/share/metainfo/dev.rustphp.RustPHP.metainfo.xml, staged libodbc2/libltdl7,
  usr/share/doc/rustphp/THIRD-PARTY-NOTICES.txt (225,548 bytes: tracked notices + DejaVu + the stubs archive's LICENSE
  and THIRD_PARTY_REVISION).
- `snap install --dangerous --classic`: exported /var/lib/snapd/desktop/applications/rustphp_rustphp.desktop passes
  `desktop-file-validate`; `Exec=/snap/bin/rustphp %F`, `Icon=/snap/rustphp/current/meta/gui/icon.svg`,
  `StartupWMClass=rustphp`, MimeType as in the source desktop file (snapd drops TryExec).
- Gap (not fixable in packaging): snapd does not register a classic snap's MIME package, so after a Snap install the
  host lacks text/x-blade, text/x-twig and application/x-composer-json; only application/x-php files associate.

### Headless run

`/snap/bin/rustphp <proj> --open-file src/Greeter.php --screenshot …` on a private Xvfb (:89), `WAYLAND_DISPLAY` and
`DBUS_SESSION_BUS_ADDRESS` unset, private `dbus-run-session`, `XDG_RUNTIME_DIR`, `TMPDIR`, `RUSTPHP_CONFIG_DIR`:
X11 backend; screenshot inspected (both revisions): full IDE, PHP highlighting, `src` Sources Root `App\`, PHP 8.5,
0 findings; X11 `WM_CLASS` = `"", "rustphp"`. No keyring (private session bus).

### Tidy-up

`snap remove --purge rustphp` and `snap remove --purge rustup` (no /root/snap/rustphp, /root/snap/rustup or exported
desktop file left); scratch HOME, private rustup/cargo homes, staging/parts/stage/prime, the .snap and run dirs deleted
(6.8 GB); `~/snap` unchanged (176 KB). snapcraft itself is left for the orchestrator to remove.
