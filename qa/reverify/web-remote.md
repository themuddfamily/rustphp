# Linux re-verification: rows 682 (Web Browsers and Preview), 487 (Remote targets: SSH), 683 (SSH preview)
2026-11-25, main eb6b9e37, headless (Xvfb) only.

## 487 — Remote execution targets: SSH
Throwaway sshd: `docker run` of the existing local image `rustphp-xdebug-ssh:8.3` (PHP 8.3.36) on 127.0.0.1:2222,
user `dev` with a generated ed25519 key and a random password (both under /tmp/rustpy-work/tmp/reverify-c, deleted
afterwards); Composer 2.11.1 copied in for the Composer consumer. Host key pinned via ssh-keyscan (StrictHostKeyChecking=yes).
- `rustphp-project` `real_ssh_key_probe` — PASS: probe over `ssh -i` (version 8.3, sapi cli, extensions, ini scan dir,
  `-d memory_limit` option), phpinfo parse, mapped scripts run with local↔remote path mapping.
- `rustphp-project` `real_ssh_password_probe_without_tty` — PASS: saved-password auth through the askpass bridge, no TTY.
- sshd log: 6 `Accepted publickey`, 2 `Accepted password` (tests really hit the container).
- `rustphp-run` tests/ssh_acceptance.rs: `real_ssh_preview_routes_through_the_relay_with_key_and_password_authentication`
  — PASS (also row 683's SSH routing, re-confirmed); `real_ssh_composer_runs_through_the_interpreter_with_key_and_password_authentication`
  — PASS once Composer is on the remote PATH (first run failed 127: the image had no composer; environment, not code).
  Suite 3/0.
- Not run: SSH Xdebug debugging (`php_debug_acceptance_tests`, needs a host dir shared into the sshd; Docker here cannot
  bind-mount /tmp paths). Docker/Compose/Vagrant passed previously (roadmap notes). WSL and VirtualBox/libvirt remain.

## 682 — Web Browsers and Preview (Linux)
- Embedded WebKitGTK (wry 0.57, libwebkit2gtk-4.1 2.52.6): new gated test
  `web_preview_host::webkit_acceptance::webkitgtk_child_view_loads_runs_javascript_and_follows_a_link`
  (`RUSTPHP_WEBKIT_ACCEPTANCE=1`, `--features native-web-preview`, Xvfb) — PASS. The actual `Host` child view inside an
  eframe X11 window loaded a local page, ran its JavaScript (title `js-42` → `Event::Title`), followed a same-origin
  link (`Event::Navigated` …/next, title `next-42`) and refused a cross-origin navigation to `localhost`
  (`Event::External`; the server never received `/blocked`). Events:
  `nav:/ , title:js-42, nav:/next, title:next-42, external:http://localhost:PORT/blocked`; requests `/`, `/next`.
  (An AccessKit thread panics on the missing AT-SPI bus under Xvfb; harmless, test passes.)
- Configured browsers (`browser_acceptance`, ignored tests, run on CPUs 0,2 at nice 10, Xvfb):
  - Firefox (Playwright build 1543, WebDriver BiDi) — PASS (22.7 s): stock entry detected on PATH, render + JS + CSS,
    link navigation, back with unsaved text, save → reload, Markdown via a custom browser entry, owned tree retired.
  - Google Chrome 158 (/opt/google/chrome, CDP) — all functional steps PASS (render, js 42, CSS rgb(12, 34, 56),
    navigation, history back, save → reload); then FAILED the test's resource-admission guard "browser descendants must
    retain reduced priority": running as root, Chrome renices one of its own processes to −8. Environmental (root),
    not a RustPHP behaviour; rerun as a non-root user to close.
- Outstanding unchanged: WebView2 (Windows), WKWebView/Safari (macOS).

## Finding: feature-enabled test link
`cargo test -p rustphp-ui --features native-web-preview` fails to link (rust-lld duplicate `_pcre2_*` symbols: the
static `pcre2-sys` (PCRE2_SYS_STATIC=1) and the PCRE2 that `libgit2-sys` vendors). Worked around for this run with
`cargo rustc --profile test … -- -C link-arg=-Wl,--allow-multiple-definition`. The native-web-preview release binary
link should be checked; a real fix is to build libgit2-sys against the same PCRE2 or drop one copy.


### Fixed (fix/pcre2-link, e648f3be)
Root cause was worse than a link error: `pcre2-sys` (static) and `libgit2-sys` (bundled `deps/pcre2`, PCRE2 10.47)
compiled two PCRE2 versions with identical symbols, so the default build silently took each symbol from whichever
copy the linker met first. `pcre2-sys` is dropped; `rustphp-analysis` calls the libgit2-bundled PCRE2 through
`src/php/pcre2_ffi.rs` (the 9 compile/config/error functions and constants it uses), with `libgit2-sys`
`vendored` so that copy is always present; `.cargo/config.toml` (only `PCRE2_SYS_STATIC=1`) removed; Cargo.lock and
qa/Cargo.lock refreshed offline. One PCRE2 on every target (libgit2-sys builds it for Windows too).
Verified: `rustphp-analysis` suite 0 failures (67 test binaries, incl. the preg_* validation tests);
`cargo test -p rustphp-ui --features native-web-preview --no-run` links with no duplicate symbols and no extra link
args; `cargo check --release -p rustphp --features native-web-preview` passes (2 pre-existing warnings in
feature-gated UI code: unused `HasWindowHandle` import in web_preview_host.rs, unused `php_diagram`). Windows
cross-build not run.

## 2026-11-26 follow-up (verify/chrome-ssh, main e7ce87b7; CPUs 12-23)

### 682 — Chrome configured browser as a non-root user: PASS
`configured_app_chrome_renders_navigates_reloads_saved_source_and_retires_owned_tree` (ignored test, lib test binary
copied to a directory `nobody` can read) run as `runuser -u nobody` with HOME/TMPDIR under
/tmp/rustpy-work/tmp/chrome-c, CPUs 12,14 (two physical cores), nice 10, Google Chrome 158 (/opt/google/chrome,
`--headless=new`, CDP), websocket-client venv: **1 passed in 9.1 s**, including the resource-admission guard
(every browser descendant keeps the two-core affinity and nice ≥ 10). The earlier failure was only Chrome running
as root renicing its own process. No packages installed, no users created.

### 489 — Remote PHP interpreter over SSH: PASS
Throwaway sshd: `docker run` of the existing local image rustphp-xdebug-ssh:8.3 (PHP 8.3.36 + Xdebug, OpenSSH 10),
user `dev` with a generated ed25519 key and a random password, Composer 2.11.1 copied in, a host directory shared at
the same path (/mnt/wsl/…: the snap Docker cannot mount /tmp paths). Test-environment note: OpenSSH 10's default
`PerSourcePenalties` locks out the single Docker NAT source after the tests' intentional failed/no-auth
connections (ssh-keyscan, wrong-password checks); the throwaway sshd ran with `PerSourcePenalties no`.
- rustphp-project `real_ssh_key_probe`, `real_ssh_password_probe_without_tty`: 2/0 — interpreter probe (version 8.3,
  SAPI, extensions, ini scan dir, `-d` options), phpinfo, path-mapped script runs; key and saved-password auth.
- rustphp-run `ssh_acceptance` (preview relay; Composer through the SSH interpreter): 3/0 after a fix (below).
- rustphp-ui `ssh_interpreter_debugs_a_script_and_a_phpunit_test_through_a_reverse_forward`: 1/0 (3.1 s) — SSH
  interpreter saved with path mappings, a script and a PHPUnit test run and debugged with Xdebug through the SSH
  process's owned `-R` reverse forward, remote file URIs mapped back to the project.
- sshd log: 41 `Accepted publickey`, 18 `Accepted password`.

**Fixed (5815e1ba):** after the integration-test consolidation the askpass helper still invoked the test binary with
`--exact askpass_process`; the test is now `ssh_acceptance::askpass_process`, so password-authenticated SSH runs in
the `run` test binary got no password. Other consolidated binaries already use module-qualified selectors.

Not covered here: WSL interpreters (Windows), VirtualBox/libvirt Vagrant providers.
