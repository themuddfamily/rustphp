# Packaging re-verification: roadmap rows 808 / 809 (Linux parts, Windows cross-build) — 2026-11-25

Base: main eb6b9e37. Builds through the capped wrapper into the shared target (release profile, `--target x86_64-unknown-linux-gnu
--features native-web-preview` as `build-tar.sh` does). Package outputs were written to /tmp/rustpy-work/tmp/reverify-d/pkg,
inspected by extraction (no system install), hashed, then deleted.

## Release blocker (FAILED): the shipped release configuration does not link

`cargo build --locked --release -p rustphp --target x86_64-unknown-linux-gnu --features native-web-preview` fails at the final link:

    rust-lld: error: duplicate symbol: _pcre2_utt_size_8 / _pcre2_utt_8 / _pcre2_utt_names_8 …
      defined in libgit2-sys (libgit2/deps/pcre2, PCRE2 10.47) and in pcre2-sys (upstream/src, PCRE2 10.46)

- `git2` (rustphp-vcs) always vendors libgit2 and its builtin PCRE2 (`GIT_REGEX_BUILTIN`; libgit2-sys 0.18.8 has no switch).
- `pcre2-sys` (rustphp-analysis, native PCRE validation) is forced static by `.cargo/config.toml` `PCRE2_SYS_STATIC = "1"`.
- Debug builds link only because lazy archive resolution happens to pull each symbol from one archive; with release thin LTO the
  native archives are ordered libgit2 before pcre2-sys, so both copies' `pcre2_tables.o` are loaded. Even in debug, which copy's
  objects serve a given symbol depends on link order (two PCRE2 versions in one binary; 133 vs 137 pcre2 symbols, JIT only in pcre2-sys).
- Diagnostic build used for the rest of this file: `PCRE2_SYS_STATIC=0` (env override only, no repo change). It links; every pcre2
  symbol then resolves to libgit2's bundled 10.47 (`pcre2_compile_8` is local `t`; `libpcre2-8.so` is dropped by `--as-needed`,
  not in DT_NEEDED). Fix options for the orchestrator: (a) unify on one PCRE2 — e.g. patch/vendor libgit2-sys to build without its
  pcre2 sources so libgit2 uses pcre2-sys's copy (public API only); (b) system pcre2 for pcre2-sys (`PCRE2_SYS_STATIC=0`), accepting
  the link-order dependence; (c) `lto = false` for release (unverified, still order-dependent). Not changed here: it is a dependency
  policy decision (the config comment requires the bundled grammar).

## Linux artifacts (built with the diagnostic link above)

| Artifact | Size | SHA-256 |
|---|---|---|
| rustphp-0.1.0-linux-x86_64.tar.gz (`packaging/linux/build-tar.sh`, RUSTPHP_NO_BUILD=1) | 61,110,618 | b1efdf84785611a6bb2cd887557fccb639147ad0f0a5893a126e332705a07338 |
| rustphp_0.1.0-1_amd64.deb (`build-deb.sh --no-build --target …`, cargo-deb + dpkg-shlibdeps) | 39,934,248 | 1a6a2c43a0173b989ad6ed2cecef5365ded5b9633ac7744f1061ec679a0b8cf3 |
| rustphp-0.1.0-1.x86_64.rpm (`build-rpm.sh --no-build --target …`, cargo-generate-rpm; the repo does not use rpmbuild) | 45,124,830 | a363b4a5328961c50fdfa3284723d5e47ec51571492bbaee5e5b418c91e4ecd6 |

- tar.gz: updater contract layout — top-level `rustphp` (stripped, 169,764,256 B), `pstorm` wrapper, `rustphp.desktop`, `rustphp.svg`,
  `icons/hicolor/*`, `rustphp-mime.xml`, `THIRD-PARTY-NOTICES.txt`. Extracted binary prints `RustPHP 0.1.0`; Xvfb smoke
  (`RUSTPHP_SMOKE_PROFILE=release`) opened a project, highlighted PHP and ran it (`Hi x`, exit code 0).
- deb (dpkg-deb -I/-c/-x): Package rustphp 0.1.0-1 amd64, Section devel; Depends from shlibdeps (libc6, glib, gtk3, webkit2gtk-4.1,
  javascriptcoregtk, soup3, libodbc2, libssl3, zlib) + `libgtk-3-0 | libxkbcommon0`; Recommends php-cli, composer, libxkbcommon-x11-0,
  libegl1 | libgl1. Files: /usr/bin/{rustphp,pstorm}, desktop file, hicolor 16–512 + scalable icons, metainfo, mime package,
  notices + copyright.
- rpm (rpm -qip/--requires/--recommends; extracted with rpm2archive): rustphp 0.1.0-1 x86_64, Apache-2.0, auto Requires (sonames incl.
  libodbc.so.2, libwebkit2gtk-4.1, libxkbcommon), Recommends php-cli, composer, libxkbcommon-x11, libEGL or libGL; same 16 files as the
  deb, mime package byte-identical to the deb's.
- Extracted desktop file: `desktop-file-validate` OK (deb and rpm); `appstreamcli validate --no-net` on the extracted metainfo:
  "Validation was successful: pedantic: 1"; `scripts/distribution-fixtures.py` 7/7 OK.
- MIME associations, resolved through a real `update-mime-database` over freedesktop.org.xml + the packaged rustphp.xml and
  `gio info`: a.php → application/x-php, b.phtml → application/x-php, c.blade.php → text/x-blade, d.twig → text/x-twig,
  composer.json → application/x-composer-json; all four types are in the desktop file's MimeType=. `/usr/bin/pstorm` execs rustphp.
- Identity: APP_ID `dev.rustphp.RustPHP` matches metainfo, Flatpak manifest id and desktop StartupWMClass/Icon; update feed
  `https://api.github.com/repos/themuddfamily/rustphp/releases`, channels stable/eap (rustphp-core identity.rs).

## Auto-update

- `cargo test -p rustphp-updates`: lib 31/0 (1 ignored), github_fixture 3/0; rustphp-ui `update` filter 13/0.
- Real self-update acceptance (`local_feed_install -- --ignored`) against a locally served HTTPS GitHub-Enterprise-style feed
  (own CA via SSL_CERT_FILE, `https://127.0.0.1:18443/acme/rustphp`) carrying the tar.gz above + SHA256SUMS: 1/0. Server log:
  releases list ×2, SHA256SUMS, archive — all 200. The detached helper replaced the dummy installed `rustphp` with the archive's
  binary (169,764,256 B) and it runs `RustPHP 0.1.0`; staging folder removed afterwards.

## Not built here

- Flatpak: no runtimes installed (only the flathub remote); the manifest needs org.gnome.Sdk 49 + rust-stable extension downloads
  and generated cargo-sources.json, then a full sandboxed compile — not feasible offline. Manifest parses (id dev.rustphp.RustPHP,
  command rustphp, modules unixodbc + rustphp).
- AppImage / Snap: appimagetool and snapcraft are not installed (not installed per instructions).
- macOS dmg / notarization: needs macOS hardware.

## Windows

Disk: 245G free before; the two cross-build caches (~10G) were deleted afterwards. Artifacts inspected, never run.

- GNU portable (`scripts/build-windows.sh`, mingw, x86_64-pc-windows-gnu, default static PCRE2 — links): rustphp-windows-x86_64.zip
  61,690,332 B, sha256 2dd0398068c6d31ee9c79a0bae6e50ef021a30d7d11523f60f9dff5cabc647ab, contains rustphp.exe (177,168,914 B, PE32+
  GUI x86-64) + THIRD-PARTY-NOTICES.txt; imports only OS DLLs (kernel32, user32-family, odbc32, winhttp, uiautomationcore, …);
  ICON + GROUP_ICON resources (9 images).
- MSVC (the target release.yml ships; `cargo xwin build --release --target x86_64-pc-windows-msvc --features native-web-preview`,
  default static PCRE2 — links with lld-link, so the duplicate-symbol failure is specific to the Linux link): GUI AMD64 exe with the
  icon resources. FIXED: it imported VCRUNTIME140.dll / VCRUNTIME140_1.dll and the api-ms-win-crt-* UCRT set, and nothing in the
  MSI/MSIX/portable packaging ships or requires the VC++ Redistributable, so it would not start on a clean Windows. `.cargo/config.toml`
  now sets `+crt-static` for x86_64/aarch64-pc-windows-msvc; rebuilt exe (156,137,984 B, sha256 eda6c224…0744) imports only OS DLLs
  (0 vcruntime/api-ms-win-crt entries).
- Not built: MSI (WiX/.NET, Windows-only in release.yml), Inno Setup, MSIX (`makemsix` not installed; building it needs a network
  clone). GUIDs/associations remain covered by `scripts/distribution-fixtures.py` (7/7). No VERSIONINFO or application-manifest
  resource in either exe (Explorer shows no product/version details) — observation, not changed.

## Observations (not changed)

- Product text reads "a rustphp-like PHP IDE" / "rustphp-style PHP IDE" (deb Description, rpm Summary, desktop Comment,
  identity DESCRIPTION) — apparently from the project-wide name replacement (5ce26378); worth a wording pass.
- Maintainer `maintainers@rustphp.invalid`, signing identities and MSIX Partner Center identity remain placeholders (row 809's
  known gap).
