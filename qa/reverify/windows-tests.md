# Windows test portability (windows-2025 CI leg) — 2026-11-27

Cross-built with MinGW (`x86_64-pc-windows-gnu`, routed `/tmp/rustpy-work/cargo.sh`, mingw linker env as in
`scripts/build-windows.sh`) and run on the user's Windows 10.0.26300 PC through interop from
`C:\Users\Public\rustphp-acceptance` (console only; `RUSTPHP_CONFIG_DIR`, `TEMP`, `TMP` inside that folder;
`--test-threads=4`; 15-minute cap per executable with `taskkill /T` on expiry). The folder was deleted afterwards.

## rustphp-project — fixed

| Configuration | Before | After (Windows) | Linux |
|---|---|---|---|
| lib, default (PHP-only) | 230 passed / 19 failed | 250 / 0, five consecutive runs | 259 / 0 |
| lib, `--features python` (what the workspace CI build compiles) | 286 / 7 | 293 / 0 | 314 / 0 |
| integration `project`, python | did not compile on Windows | 13 / 1 — the one failure needs a real Python (`setup_lifecycle::real_stdlib_environment…`, "Python is needed"; the CI runner has one, this PC has none) | 21 / 0 |

Product bugs found by the Windows run and fixed:
- `php_config::xml::validation_schema` treated every absolute Windows XSD path (`C:\…`, a URL with the scheme
  `c`) as a remote URL and refused offline validation; `schema_for` built mixed-separator paths
  (`C:\p\vendor/phpunit/…`). Drive letters are no longer URLs; relative schema paths are joined segment by segment.
- `project::resolve`: a rooted driveless path (`/`, `/opt/python`) is not `is_absolute()` on Windows and was put
  *inside* the project — an SDK path saved back as `opt/python`, a `/` content root mistaken for the project. It now
  resolves on the project's drive.
- Canonical paths in Windows' verbatim spelling (`\\?\C:\…`) did not compare equal to ordinary paths:
  `rustphp-core`'s `vfs::normalize_path` (used for workspace/project stores) and the workspace folders now return the
  ordinary spelling (`without_verbatim_prefix`, `canonicalize_plain`); a copied legacy project now relocates its
  roots (the standard library re-adds the verbatim prefix internally where long paths need it).
- Compose short volume syntax split a Windows drive source (`C:\app:/var/www:ro`) at the drive colon.
- Python framework scaffolds (Django/Flask) built `templates\index.html` with `Path::join` and then rejected it as
  an unsafe plan path; plan paths are `/`-separated on every platform.
- Native skeleton process supervision lost output written while the drain thread was peeking an empty pipe
  (`finished` was read after the peek) — intermittent on Windows; now read before the peek.

Test-only portability: a `test_paths::abs`/`abs_str`/`file_url` helper gives per-OS absolute test paths (`/work/a` on
Unix, `C:\work\a` on Windows); remote container/VM paths stay POSIX; Windows venv layout (`Scripts\python.exe`);
TOML literal strings for Windows paths; process-supervision timing bounds on Windows stay below the fixtures'
lifetimes (slower process creation); Windows compile fixes in `rustphp-project` (setup_lifecycle imports),
`rustphp-run` (fixture `symlink_dir`) and `rustphp-notebook` (Linux-only Jupyter acceptance gated to Linux).

## Workspace on Windows (what the windows-2025 leg will hit)

Built `cargo test --workspace --exclude rustphp-ui --tests` (workspace feature unification, i.e. `python` on) at
d24fd3aa — before the core/canonical-path fixes above, so some failures below may already be fixed — and ran each
test executable once. `rustphp-ui` was not run: its suite contains browser/WebView2 launch code that could open
windows on the user's desktop.

| Test executable (crate:target) | Result | Passed | Failed | Ignored | Failures from fixture paths baked at build time¹ |
|---|---|---|---|---|---|
| rustphp-ai:rustphp_ai | pass | 63 | 0 | 1 |  |
| rustphp-analysis:analysis | pass | 12 | 0 | 1 |  |
| rustphp-analysis:rustphp_analysis | FAIL | 401 | 36 | 1 | 3 |
| rustphp-cli:cli | pass | 1 | 0 | 0 |  |
| rustphp-cli:rustphp_cli | FAIL | 166 | 13 | 0 | 0 |
| rustphp-console:console | pass | 8 | 0 | 3 |  |
| rustphp-console:rustphp_console | FAIL | 13 | 1 | 0 | 0 |
| rustphp-core:rustphp_core | not run (removed by Avast on copy)² | | | | |
| rustphp-db:db | pass | 1 | 0 | 6 |  |
| rustphp-db:rustphp_db | FAIL | 73 | 1 | 2 | 0 |
| rustphp-debug:debug | FAIL | 26 | 2 | 0 | 2 |
| rustphp-debug:rustphp_debug | FAIL | 173 | 5 | 1 | 0 |
| rustphp-deploy:deploy | FAIL | 3 | 1 | 0 | 0 |
| rustphp-deploy:rustphp_deploy | FAIL | 79 | 6 | 0 | 0 |
| rustphp-docker:configured_daemon | not run (removed by Avast on copy)² | | | | |
| rustphp-docker:rustphp_docker | pass | 13 | 0 | 0 |  |
| rustphp-emmet:emmet | not run (removed by Avast on copy)² | | | | |
| rustphp-emmet:rustphp_emmet | not run (removed by Avast on copy)² | | | | |
| rustphp-format:format | not run (removed by Avast on copy)² | | | | |
| rustphp-format:rustphp_format | not run (removed by Avast on copy)² | | | | |
| rustphp-gherkin:gherkin | not run (removed by Avast on copy)² | | | | |
| rustphp-gherkin:rustphp_gherkin | not run (removed by Avast on copy)² | | | | |
| rustphp-grammar:policy | not run (removed by Avast on copy)² | | | | |
| rustphp-grammar:rustphp_grammar | not run (removed by Avast on copy)² | | | | |
| rustphp-highlight:highlight | not run (removed by Avast on copy)² | | | | |
| rustphp-highlight:rustphp_highlight | not run (removed by Avast on copy)² | | | | |
| rustphp-http:http | pass | 9 | 0 | 6 |  |
| rustphp-http:rustphp_http | pass | 27 | 0 | 0 |  |
| rustphp-i18n:i18n | not run (removed by Avast on copy)² | | | | |
| rustphp-i18n:rustphp_i18n | not run (removed by Avast on copy)² | | | | |
| rustphp-index:hostile_bundles | not run (removed by Avast on copy)² | | | | |
| rustphp-index:index | FAIL | 5 | 5 | 1 | 5 |
| rustphp-index:rustphp_index | not run (removed by Avast on copy)² | | | | |
| rustphp-lsp:rustphp_lsp | FAIL | 37 | 1 | 0 | 0 |
| rustphp-net:rustphp_net | pass | 65 | 0 | 0 |  |
| rustphp-notebook:notebook | pass | 31 | 0 | 0 |  |
| rustphp-notebook:rustphp_notebook | pass | 18 | 0 | 0 |  |
| rustphp-pac:rustphp_pac | pass | 5 | 0 | 0 |  |
| rustphp-packages:packages | pass | 6 | 0 | 1 |  |
| rustphp-packages:rustphp_packages | FAIL | 76 | 3 | 0 | 0 |
| rustphp-plugins:plugins | FAIL | 33 | 10 | 0 | 8 |
| rustphp-plugins:rustphp_plugins | pass | 47 | 0 | 0 |  |
| rustphp-project:project | FAIL | 9 | 5 | 2 | 0 |
| rustphp-project:rustphp_project | FAIL | 286 | 7 | 0 | 0 |
| rustphp-refactor:no_default_isolation | pass | 1 | 0 | 0 |  |
| rustphp-refactor:rustphp_refactor | FAIL | 182 | 11 | 1 | 0 |
| rustphp-regex:rustphp_regex | not run (removed by Avast on copy)² | | | | |
| rustphp-run:run | FAIL | 35 | 12 | 6 | 10 |
| rustphp-run:rustphp_run | FAIL | 148 | 54 | 2 | 5 |
| rustphp-search:rustphp_search | pass | 32 | 0 | 0 |  |
| rustphp-search:search | pass | 2 | 0 | 0 |  |
| rustphp-secrets-dbus:configured_native_secret_service | not run (removed by Avast on copy)² | | | | |
| rustphp-secrets-dbus:rustphp_secrets_dbus | not run (removed by Avast on copy)² | | | | |
| rustphp-secrets:rustphp_secrets | pass | 25 | 0 | 0 |  |
| rustphp-semantic:rustphp_semantic | FAIL | 624 | 16 | 2 | 0 |
| rustphp-semantic:semantic | pass | 3 | 0 | 0 |  |
| rustphp-settings:rustphp_settings | not run (removed by Avast on copy)² | | | | |
| rustphp-settings:settings | not run (removed by Avast on copy)² | | | | |
| rustphp-spell:public_api | not run (removed by Avast on copy)² | | | | |
| rustphp-spell:rustphp_spell | not run (removed by Avast on copy)² | | | | |
| rustphp-syntax:rustphp_syntax | not run (removed by Avast on copy)² | | | | |
| rustphp-syntax:syntax | not run (removed by Avast on copy)² | | | | |
| rustphp-templates:rustphp_templates | not run (removed by Avast on copy)² | | | | |
| rustphp-terminal:rustphp_terminal | FAIL | 18 | 2 | 0 | 0 |
| rustphp-test:rustphp_test | FAIL | 40 | 12 | 0 | 5 |
| rustphp-test:test | FAIL | 13 | 4 | 0 | 3 |
| rustphp-text:rustphp_text | not run (removed by Avast on copy)² | | | | |
| rustphp-text:text | not run (removed by Avast on copy)² | | | | |
| rustphp-textmate:rustphp_textmate | not run (removed by Avast on copy)² | | | | |
| rustphp-textmate:textmate | not run (removed by Avast on copy)² | | | | |
| rustphp-updates:rustphp_updates | FAIL | 29 | 2 | 1 | 1 |
| rustphp-updates:updates | pass | 3 | 0 | 1 |  |
| rustphp-vcs:rustphp_vcs | FAIL | 121 | 17 | 0 | 0 |
| rustphp-vcs:vcs | FAIL | 16 | 4 | 6 | 0 |
| rustphp:binary | FAIL | 0 | 4 | 0 | 4 |
| rustphp:rustphp | not run (removed by Avast on copy)² | | | | |

¹ Tests that find fixtures through compile-time paths (`env!("CARGO_MANIFEST_DIR")`, `CARGO_BIN_EXE_*`) look under
`/root/.cache/…` → `C:\root\.cache\…` here because the executables ran outside the source tree; on CI they run in-tree,
so these failures are artefacts of this run, not CI failures.
² Avast Antivirus (active on this PC beside Windows Defender) deletes these freshly copied unsigned test executables
within seconds of the copy ("Access is denied" / "is not recognized"), and blocks running them from
`\\wsl.localhost\…` too. Not a code issue (the CI runner has no Avast); running them here needs an Avast exclusion,
which was not changed.
