# macOS acceptance: rows 808 (disk image) and 682 (WKWebView preview, Safari)
2026-12-12, branch verify/accept-macos-pack, GitHub-hosted runners (workflow `accept-macos-pack.yml`).
Build and packaging on `macos-15` (Xcode 16.4, toolchain 1.99.1); acceptance on a second runner,
`macos-latest` = macOS 26.7.3 arm64 (`VirtualMac2,1`, 1024x768 virtual display). The runners are virtual
machines: nothing here was run on real Mac hardware, and nothing on an Intel Mac (the x86_64 slice ran under
Rosetta only).

Recipe: `packaging/macos/build-unixodbc.sh --universal`, two `cargo build --release -p rustphp --features
native-web-preview` (aarch64 / x86_64, about 30 min each), `packaging/macos/build-app.sh --universal --no-build`
(hdiutil disk image, ad-hoc signature), then `scripts/qa/macos-pack/accept.sh <dmg> <probe> <out>` on the other
runner. The probe is `crates/rustphp-ui/examples/macos_browser_acceptance.rs`.

## Runs
| Run | Result |
| --- | --- |
| 48974435033 | x86_64 compile failed: `openssl-sys` found no OpenSSL (fixed, see below) |
| 48975079922 | both architectures and the probe compiled; packaging failed in `lipo -verify_arch` (fixed) |
| 48979017355 | packaged; acceptance 95 pass / 2 fail (icon without a 16 px image; a too-strict instance count in the script) |
| 48980206827 | **acceptance 99 pass / 0 fail**; `RustPHP-0.1.0-universal.dmg`, 129,132,051 bytes, sha256 `2851aa68…671dc055` |

## Checked in run 48980206827 (all pass)
- Disk image: `hdiutil verify`, mounts read-only, volume `RustPHP`, `RustPHP.app` plus the `Applications` link,
  the app's signature verifies on the image, detaches.
- Installed with `ditto` into /Applications. Bundle: `Contents/MacOS/rustphp`, `Contents/bin/rustphp` and
  `pstorm`, `PkgInfo` (`APPL????`), `Info.plist`, `rustphp.icns`, `THIRD-PARTY-NOTICES.txt` (288 KB),
  `Contents/Frameworks/libodbc.2.dylib`, `Contents/Resources/licenses` (unixODBC LGPL text and source note,
  OpenSSL licence).
- Info.plist: lint; bundle id `dev.rustphp.RustPHP`, name, executable, icon, version 0.1.0, minimum macOS 11.0,
  Retina, developer-tools category; document types `public.php-script`, `dev.rustphp.phtml`,
  `dev.rustphp.twig`, `public.json` (all Editor); imported types for `.phtml` / `.twig`; no Python types.
- Icon: `iconutil` unpacks 16, 32, 64, 128, 256, 512 and 1024 px images; the Dock shows the RustPHP logo.
- Binary: arm64 + x86_64; both slices have minimum macOS 11.0; no library outside macOS and the bundle
  (`otool -L`), the bundled libodbc likewise; both slices print `RustPHP 0.1.0` (x86_64 through Rosetta).
- Signature: `codesign --verify --deep --strict` passes, ad-hoc, identifier `dev.rustphp.RustPHP`.
  Gatekeeper (`spctl -a`): **rejected**, and no notarization ticket — expected without a Developer ID.
- Launchers: `rustphp --version` and `pstorm --version` through PATH symlinks.
- Launch Services: after registration RustPHP is offered (Open With) for `sample.php`, `view.phtml`,
  `welcome.blade.php`, `page.twig` and `composer.json`.
- The IDE renders: its own frame capture of a PHP project is written and the process closes itself; then
  `open -n RustPHP.app --args <project>` — running after 25 s with one 1024x677 window, and
  `open -a RustPHP second.php` (the "open documents" Apple Event Finder sends) opens the file as a second tab
  in the running instance (screenshots inspected: project tree, PHP highlighting, `second.php` tab; no second
  instance or window). Ends on SIGTERM, no crash report.
- Row 682, WKWebView child view (`Host` inside an eframe window, same steps as the Linux WebKitGTK test): page
  loads, its JavaScript sets the title (`js-42`), the link is followed (`/next`, `next-42`), the cross-origin
  navigation to `localhost` is reported as external and never requested. Screenshot shows the page inside the
  window.
- Row 682, built-in preview in the installed IDE (`--action WebPreview.Open` on `index.html`): the page is
  served by the preview host, rendered by WKWebView (UA `AppleWebKit/605.1.15`, no browser token), JavaScript
  and stylesheet applied, same-origin link followed; the screen capture shows the second page in the Web
  Preview tool window.
- Row 682, browsers through the stock entries and the launch planner (`open -a <App> $URL$`, launcher run
  session): Safari 27.2 loads the previewed page (render, JavaScript, CSS, link) and the Open URL address with
  an escaped space, an option-like value and quotes arrives unchanged as one argument. Chrome 158 and
  Firefox 161 pass the same page test. Unsafe URLs (javascript:, credentials, control characters) are rejected.

## Not covered / remaining
- Developer ID signing and notarization: blocked on the owner's Apple Developer account (`CODESIGN_IDENTITY`,
  `NOTARY_PROFILE`). Until then Gatekeeper rejects the downloaded app.
- Real hardware (Apple Silicon and Intel), a Retina display, Finder's drag-install and double-click: runners
  are VMs and the script copies with `ditto` and opens with `open`.
- Microsoft Edge did not load the page within 90 s on the runner (the launcher exited 0; first-run screen of
  the runner's Edge, not investigated; informational in the script).
- Safari "save, then reload" and history-back automation (the Linux configured-browser tests drive Chrome and
  Firefox over a debugging protocol; Safari was only launched and observed through page beacons).
- The disk image comes from `hdiutil` (no `create-dmg` Finder layout on the runner).
- Seen on every IDE screenshot at the runner's 1024 px width: a light outline around the editor area that runs
  past the right window edge, and the bottom tool strip is clipped. It is in the IDE's own frame capture too,
  so it is not macOS compositing; not investigated here.

## Bugs fixed on this branch
- The app could not start on a Mac without Homebrew: the binary loaded Homebrew's `libodbc` (and would have
  loaded Homebrew's OpenSSL). `build-unixodbc.sh` builds the pinned unixODBC 2.3.12 (same archive as the
  Flatpak manifest, own libltdl) for both architectures; `build-app.sh` copies every non-system library into
  `Contents/Frameworks`, rewrites the load paths, signs nested code first and ships the licences.
- OpenSSL (needed by libssh2) is compiled into the macOS binary (`git2` `vendored-openssl`, macOS only;
  `openssl-src` added to both lockfiles). Without it the x86_64 half of the universal build cannot link.
- `build-app.sh --universal` always failed: `lipo -verify_arch` was called with the file last.
- `rustphp.icns` had no 16 px and no 32 px (1x) image (Pillow's writer omits them); `generate-icons.py` adds
  `icp4`/`icp5`.
- `release.yml` macOS job: `macos-14` is no longer offered; now `macos-15` with the unixODBC step.
