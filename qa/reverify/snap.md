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
