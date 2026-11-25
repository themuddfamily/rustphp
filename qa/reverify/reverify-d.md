# Re-verification batch D (run/debug/test, VCS, web stack, platform) — 2026-11-25

Base: main 5ce26378. Tests: `--no-default-features`, capped wrapper. GUI: `scripts/smoke.sh` (Xvfb), screenshots inspected.
Crate suites (all green): rustphp-run 262/0, rustphp-debug 171/0, rustphp-test 69/0, rustphp-vcs 168/0, rustphp-gherkin 44/0,
rustphp-console 12/0, rustphp-terminal 21/0, rustphp-cli 199/0, rustphp-lsp 34/0 (non-Python set; Python tests are feature-gated), rustphp-i18n 71/0, rustphp-secrets 26/0,
rustphp-db 74/0 (after rusqlite 0.41), rustphp-format 158/0 lib (+4 new regression tests), rustphp-emmet 73/0,
`rustphp --test pty_redirected_input` 2/0, rustphp-ui lib 2202/1 (the 1 failure is `scheme_php_pages::newest_confirmed_reference_resources_match_one_pinned_artifact`,
php-marker-map.json size 3507 vs pinned 3467 — color-scheme row, outside batch D).

| Line | Row | Status | Evidence |
|---|---|---|---|
| 539 | Run/Debug Configurations dialog | VERIFIED | ui: run_config_dialog 7, run_launch::rerun_tests 11 (+ launch/before-launch tests); rustphp-run 262/0; smoke `--run` launched main.php via /usr/bin/php |
| 553 | Services tool window | FIXED+VERIFIED | ui services_panel/services_workspace/docker_state 9; smoke `--tool services` lists real Docker containers/images/compose. Fixed: tree panel grew over the window, console placeholder wrapped one glyph per line (d404f32e) |
| 556 | Console view | VERIFIED | rustphp-console 12/0, ui console_view+console_panel 23; smoke: ANSI colour, stderr in red, file:line hyperlink underlined, soft wrap/scroll-to-end/print/find/clear controls |
| 558 | Process management | VERIFIED | rustphp-run 262/0 (env/cwd/kill-tree/decoding), `pty_redirected_input` 2/0; smoke exit code 255 reported for uncaught exception |
| 561 | Debugger UI framework | VERIFIED | rustphp-debug 171/0; ui debug_panel/breakpoints/debug_editor/php_debug_ui 52; smoke `--tool debug` renders idle Debug window |
| 601 | Test runner + coverage frameworks | VERIFIED | rustphp-test 69/0; ui test_panel+coverage_panel 18; smoke `--tool tests` (rerun/rerun-failed/filters/auto-test/export/coverage controls) |
| 612 | Gherkin `.feature` editing | VERIFIED | rustphp-gherkin 44/0 |
| 617 | Profiler UI framework | VERIFIED | ui profiler_panel+php_profiler_ui 12; smoke `--tool profiler` (own/total time, calls, navigate to source, compare, SVG export) |
| 625 | Analyze Stack Trace dialog | VERIFIED | ui stack_trace 10 (stack_trace::tests 9, stack_trace_ui 1) |
| 633 | VCS detection & mapping | VERIFIED | rustphp-vcs mapping 6 (in 168/0); smoke: git root detected, branch `feature` in toolbar/status bar |
| 634 | Local Changes / Commit, changelists | VERIFIED | ui commit_workspace/php_save_commit_ui 22; smoke `--tool git`: Local Changes (3), Default changelist, modified src/A.php, commit box, shelve/patch/stage controls |
| 636 | Git Log | VERIFIED | rustphp-vcs log_workspace 6, graph 3; smoke `--tool gitlog`: two commits, branch/HEAD labels, graph, filters |
| 637 | Branches popup & operations | VERIFIED | rustphp-vcs branches 4; ui push_dialog/git_panel; smoke `--tool branches` |
| 638 | Git operations | VERIFIED | rustphp-vcs ops 11, job 11, push 9, operations_workspace 6, workflow 8, ssh_transport 8 (all in 168/0); ui git_panel 26 |
| 639 | Diff & merge viewers | VERIFIED | ui merge_tool/diff_view/directory_diff 39; rustphp-vcs merge_text |
| 640 | GitHub / GitLab | VERIFIED | rustphp-vcs github 10; ui github_panel 2 (no live account — network flows by fixtures only) |
| 641 | Mercurial / Subversion / Perforce | VERIFIED | rustphp-vcs other_vcs 17; ui other_vcs_ui 2 |
| 642 | Local History | VERIFIED | rustphp-vcs local_history 6; ui local_history 4 |
| 643 | Changelists & tasks | VERIFIED | ui task_trackers+tasks_ui 12 |
| 797 | Web development stack | VERIFIED | rustphp-emmet 73/0; ui web_languages/web_preview 25 (JS/TS via language servers by fixtures); npm/Node rows tracked separately (line 798 partial) |
| 810 | Command-line launcher | VERIFIED | rustphp-cli 199/0 (args: diff/merge/format/inspect/--wait/--line); real runs: `rustphp format -allowDefaults` reformatted PSR-12, `rustphp inspect proj Default out -format plain -v2` reported undefined var/unused local, `diagnostics`, `completions bash` |
| 814 | Config dirs, logs, diagnostics | VERIFIED | `rustphp diagnostics --output diag.tar.gz` → logs/rustphp.log + report.json under isolated RUSTPHP_CONFIG_DIR; ui dialog/project tests |
| 816 | Internationalization | VERIFIED | rustphp-i18n 71/0; ui i18n/ime/fonts 38 |
| 828 | Security & trust | VERIFIED | rustphp-secrets 26/0; ui trust tests 22 (trust dialog / safe mode) |
| 833 | Quality infrastructure | FIXED+VERIFIED | unit tests per crate (above); ui_snapshot 6/0; qa benches compile (`cargo bench --no-run`, not run); CI matrix ubuntu/windows/macos in .github/workflows/ci.yml; fuzz: `cargo fuzz run php` found 4 crashes — formatter idempotence "<?php"→"<?php\n"→"<?php\n\n" (8f1a3b08), CRLF gap kept verbatim became "\r\r\n" (41571531), and two oracle gaps: modifier-order conversion and PHPDoc layout whitespace not normalized by the public fingerprint (3e598a60, 22ed39ed; new `fingerprint_normalizing_docs`); regression tests + corpus seeds (88bdad28); all 4 inputs replay clean and a final 300 s run did 650,859 execs with no crash; `cargo deny` was red (vulns: rustls-webpki, webpki-roots, cookie, libz-sys, pulldown-cmark, url, SQLite CVE via rusqlite 0.37; yanked clipboard-win/async-executor; bzip2-1.0.6 licence) → fixed 30592d77/d404f32e: all four checks ok. Windows/macOS CI legs not run locally (UNVERIFIED part) |
| 838 | LSP server | VERIFIED | rustphp-lsp 34/0 (non-Python set; Python tests are feature-gated); real `rustphp lsp` over stdio: initialize caps (completion/hover/definition/references/rename/formatting/semantic tokens/inlay hints), diagnostics, hover with PHPDoc, cross-file definition, member completion, clean shutdown/exit 0 |

Fix commits on verify/reverify-d: 30592d77 (deny: dependency updates, notices, bzip2 licence), d404f32e (rusqlite 0.41 + reviewed
unmaintained-advisory ignores; Services tree width), 8f1a3b08 (open-tag idempotence), 3e598a60 (modifier-order fingerprint;
rusqlite progress_handler results), 22ed39ed (doc-normalized fuzz oracle), 41571531 (CRLF idempotence), 88bdad28 (corpus seeds).

Notes for the orchestrator: (1) a worktree `cargo build` with the shared CARGO_TARGET_DIR overwrites `/root/rustphp/target/debug/rustphp`
(it held this branch's binary from 13:56 until main is rebuilt); (2) `cargo fuzz run` writes new corpus/artifacts into the checkout it runs in.
