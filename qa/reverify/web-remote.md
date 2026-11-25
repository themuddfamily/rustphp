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

