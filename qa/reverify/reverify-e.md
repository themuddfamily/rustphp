# Re-verification batch E — IDE shell, settings, tool windows (roadmap §5.1 / §6)

Base: main 5ce26378, PHP-only debug build (`--no-default-features`), 2026-11-25.
Suites (main checkout, all green): rustphp-ui lib 2202 passed / 1 failed (out of batch: see Notes) / 51 ignored;
rustphp-cli 197+2; settings 200+85; plugins 47+56; terminal 21; vcs 146+7; db 74+1; deploy 92+8; docker 13; http 27+9;
secrets 26; net 68; index 80+11; ai 63; updates 31+3; rustphp-lsp gateway 5. Live-service fixtures stay `#[ignore]`d.
GUI: `scripts/smoke.sh` on Xvfb against a small Composer/PHP project; every screenshot below was inspected.
Fixes (branch verify/reverify-e): 106 focused rustphp-ui tests pass (`remote_gateway settings_ui terminal services
db_panel search_ui remote_development`), PHP-only and `python` `cargo check -p rustphp-ui` clean.

| Line | Row | Status | Evidence |
|---|---|---|---|
| 650 | Welcome screen | VERIFIED | smoke `--welcome`: RustPHP logo, New/Open/Get from VCS, PHP project types (Empty/Composer/Laravel/Symfony/WordPress/Drupal), guides; 17 welcome tests |
| 651 | Main window, menu, toolbar, nav bar, status bar | VERIFIED | smoke main window: menus, run toolbar, breadcrumbs, stripes, status bar (LF/UTF-8/indent/PHP 8.1/interpreter/Xdebug); 21 menu/toolbar/status tests |
| 653 | Tool windows framework | VERIFIED | smokes of Project/Structure/Problems/TODO/Terminal/HTTP/DB/Diagram/Services/Notifications/AI/Learn panels docked left/bottom/right; 39 tool-window tests |
| 654 | Popups, dialogs, notifications, progress | VERIFIED | Settings, Tip of the Day, Keyboard Shortcuts, Find in Files, Switch Task popup, Deployment/CWM/Remote dialogs render; 110 popup/dialog/notification/progress tests |
| 655 | Keymaps (presets, custom, conflicts) | VERIFIED | 98 keymap preset/shortcut/conflict tests (settings `contrib::keymaps_and_shortcuts`, ui keymap); Keyboard Shortcuts reference smoke |
| 656 | Appearance & Behavior settings | VERIFIED | smoke Settings › Appearance (Darcula/Light/HC, JSON UI themes, language/region, tooltips); 36 appearance/theme tests; settings crate 200 |
| 657 | Editor settings pages | FIXED+VERIFIED | Editor tree showed a second "General" node and children before their parent pages → reordered (2c3c1eae); 47 editor/settings_ui tests |
| 659 | Plugins | VERIFIED | smoke Settings › Plugins (Installed/Marketplace/Install from Disk); plugins crate 47 + catalog 13 + manifest 18 + registry 23 + csv_plugin 2 |
| 663 | Help & onboarding | VERIFIED | smokes: Tip of the Day, Keyboard Shortcuts reference (PDF export), Learn panel (21 PHP lessons incl. Run a PHP Script / Xdebug / PHPUnit); 52 tips/learn/diagnostic tests; CollectDiagnostics smoke ran |
| 670 | Terminal | FIXED+VERIFIED | smoke `--terminal "php index.php"` prints "Hello, World!" with tabs/split/find/blocks; terminal crate 21 + 29 ui tests. Toolbar "Python Console" button now opens the PHP Console in PHP builds (b24be531) |
| 671 | Project/Structure/Bookmarks/TODO/Problems/Find/Hierarchy/Docs/Notifications | VERIFIED | smokes: Project tree (PSR-4 source root), Structure (namespace/class/methods), TODO (1 item), Problems, Find in Files (6 matches), Hierarchy, Notifications; 157 tests. Find mask placeholder `*.py` → `*.php` (f4aa7994) |
| 672 | Markdown editor + preview | VERIFIED | smoke README.md split editor/preview rendering heading/emphasis/link/list; 25 markdown tests |
| 673 | reStructuredText | VERIFIED | smoke notes.rst split preview renders title + strong text; 39 rst tests |
| 674 | Data file editors | VERIFIED | smoke data.json / .env / composer.json typed in tree and highlighted; 91 json/yaml/toml/xml/csv/env/docker/k8s/actions tests |
| 677 | External Tools | VERIFIED | 26 external-tool tests (`external_tools_cannot_smuggle_shell_commands`, menu placements, ssh settings) |
| 678 | File Watchers | VERIFIED | 16 watcher tests incl. `file_watchers::php_presets_rewrite_the_changed_file_with_project_tools` |
| 680 | Actions on Save | VERIFIED | 21 tests incl. `php_actions_on_save_optimize_imports_and_run_the_fixer` |
| 684 | Diff & Merge | VERIFIED | smoke `rustphp diff left right`: side-by-side, word diff, 2 changes, navigation; 85 diff/merge tests |
| 685 | Server Certificates, HTTP Proxy, Passwords | VERIFIED | Settings tree shows HTTP Proxy/Passwords/Server Certificates; secrets 26, net 68, 89 cert/proxy/password tests |
| 686 | Tasks & Contexts, time tracking, Startup Tasks, Settings Sync | VERIFIED | smoke tasks.switch popup (Default task, time); `tasks::*` 6 tests, `settings_sync::*` 6, 23 startup tests |
| 687 | Shared indexes | VERIFIED | rustphp-index 80 + hostile_bundles/library_walk_gate/php_engine_phars; `php_index::shared_index_export_includes_the_project_sources` |
| 691 | Deployment | VERIFIED | smoke Deployment Configuration (SFTP/rsync/FTP/FTPS/Local, auto-upload, Docker/Compose/Vagrant targets); deploy 92 + ftp_curl 2 + local_workflow 2 + ssh_tools 4 |
| 694 | Database tools | FIXED+VERIFIED | smoke Database tool window; db crate 74 + manual_submit_transaction; 49 ui db tests. Alembic/Django "Migrations awareness" section hidden in PHP builds (f3abe9df) |
| 700 | HTTP Client | VERIFIED | smoke req.http + HTTP Client panel (run/debug gutter, environments, proxy, history); http 27 + workspace 9 |
| 703 | Docker | FIXED+VERIFIED | smoke Services: real Docker engine 29.8, containers/images/compose listed; 96 docker/compose/k8s/vagrant tests. Services tree could grow over the console (one-char-wide console column) → capped width (f3abe9df) |
| 707 | Remote Development | FIXED+VERIFIED | smoke dialog; gateway tests (ui 2 + lsp 5 + cli 1). PHP builds showed Python executable/minor fields and ran `python3`/debugpy → now `php`, Python fields hidden, debug points to remote PHP interpreters (b6eea358, new test `php_builds_run_remote_files_with_php`). Real SSH/WSL thin-client acceptance not run here |
| 708 | Code With Me & AI Assistant | VERIFIED | smokes: Code With Me dialog (host/join/SSH), AI Assistant panel (provider, editor context); rustphp-ai 63, collaboration session fixtures 5 |
| 710 | Diagrams engine | VERIFIED | smoke UML from Greeter.php (class box with methods, layouts, export); 15 diagram tests incl. Doctrine diagram |

Totals: 22 VERIFIED, 6 FIXED+VERIFIED, 0 FAILED, 0 UNVERIFIED.

## Notes (out of batch / not fixed)
- `rustphp-ui` lib: `app::scheme_php_pages::tests::newest_confirmed_reference_resources_match_one_pinned_artifact` FAILS on main:
  `php-marker-map.json` is 3507 bytes vs 3467 in the pinned provenance manifest (marker map changed in c804e957
  without updating `scheme_php_pages/reference/provenance.json`). Belongs to the colour-scheme rows (§1.1/§2.3).
- Deployment default excludes are still Python-flavoured (`.venv`, `__pycache__`, `*.pyc`); harmless, and several deploy
  tests rely on them, so left unchanged.
- UML/Structure omit constructor-promoted properties (`private string $name`) — PHP model gap, not an inherited-row regression.
- Fixes were checked by unit tests only: rebuilding the GUI binary from the worktree would overwrite the shared
  `target/debug/rustphp` used by other agents. Re-smoke the terminal button, Settings tree and Services after merge.

## Follow-up fixes (branch fix/php-gaps-e, 2026-11-25)
- Structure view (row 671): constructor-promoted parameters are listed as class properties after the constructor,
  with type, visibility and `readonly`; declared properties show `readonly` too (0d2780ef).
  Test `editor::php_structure::tests::constructor_promoted_parameters_are_class_properties`.
- UML diagram (row 710): "UML from active file" reads class sources, so properties (declared and promoted) show as
  `- $name: string`, `+ readonly $tags: array`; index-only callers keep bare names (1d67d135).
  Test `app::php_hierarchy_ui::tests::diagram_lists_promoted_properties_with_visibility_readonly_and_type`.
- Deployment (row 691): PHP builds exclude `.git .svn .hg .idea .rustphp node_modules .phpunit.cache
  .phpunit.result.cache .php-cs-fixer.cache` and the anchored `var/cache var/log storage/framework/{cache,sessions,views}
  storage/logs`; `vendor/` stays deployed. The Python list is kept behind `rustphp-deploy/python`, now enabled by
  `rustphp-ui/python` (6a45f269, c4b6e909). Deploy tests use feature-aware fixtures.
- Checks: rustphp-deploy 92 + integration pass in both the default (PHP) and `--features python` builds;
  72 focused rustphp-ui tests (`php_structure php_hierarchy deploy services settings_ui`) pass with no warnings.
  Not GUI re-smoked (no `rustphp` binary built from the worktree).

## GUI re-smoke of unit-tested fixes (branch verify/resmoke-e, binary from main abd13c8a, 2026-11-25)
All via `scripts/smoke.sh` on Xvfb, no cargo build; every screenshot inspected.
- Terminal toolbar: button reads "PHP Console"; clicking it (input script) opens the PHP Console with PsySH running
  (`PsySH v0.12.24 (PHP 8.4.28)`). PASS.
- Settings tree: Editor › General followed by all its children (Appearance … Sticky Lines), then Code Editing, Code
  Completion, Font, Color Scheme › …; no second "General" node (checked after scrolling the tree). PASS.
- Find in Files: file-mask placeholder `*.php`. PASS.
- Services: with long Docker rows the tree stops short and the console column keeps its width ("Select a service to
  attach its console." on one line). PASS.
- Structure: `$count: ?int #`, constructor, then promoted `$name: string -` and `$tags: array + readonly` under the
  class; plain `$plain` not listed. PASS.
- UML from active file: promoted properties present, but rows rendered with a doubled marker (`- # $count: ?int`,
  `- - $name: string`) because the renderer prefixed every field with `- ` (and every method with `+ …()`, giving
  `greet()()` in SVG export). FIXED in 2dbb0ac2 (`field_label`/`method_label` keep existing markers and parentheses;
  test `diagram_panel::export_tests::member_rows_keep_existing_visibility_markers_and_call_parentheses`; 22 diagram /
  php_hierarchy tests pass). Not re-smoked: needs a rebuilt binary.
- Remote Development (PHP-only): dialog shows "PHP executable (explicit Run)" = `php`, no Python static minor. Running a
  file needs a connected thin-client session; not exercised (unit test `php_builds_run_remote_files_with_php` covers the
  command).

## UML re-smoke after 2dbb0ac2 (branch verify/resmoke-e2, binary from main 9cd426a5, 2026-11-25)
- "UML from active file" on a class with `protected ?int $count`, promoted `private string $name` and
  `public readonly array $tags`, plain ctor param `$plain`: the Greeter box shows `# $count: ?int`, `- $name: string`,
  `+ readonly $tags: array` — single markers, `$plain` absent. PASS (screenshot inspected).
- SVG export (typed path + "Export image / Graphviz"): text rows `Greeter`, `# $count: ?int`, `- $name: string`,
  `+ readonly $tags: array`, `+ __construct()`, `+ greet()` — no doubled markers or `()()`. PASS. The method rows were
  below the visible canvas in the 1400×900 Xvfb layout; the canvas uses the same `method_label` as the export.
- Note: when the PHP index is still building, Show Diagram reports "The PHP index is being built; try again" and the
  empty panel hint still says "open a Python file and use Navigate → Show Diagram" (Python leftover, not fixed here:
  no builds in this pass).

## Vendor-name scrub of UI/i18n/settings/highlight/CLI (branch scrub/ui, 2026-11-26)
- Bundled editor font is now DejaVu Sans Mono (regular/bold/oblique/bold-oblique, Bitstream Vera licence in
  `assets/fonts/LICENSE-DejaVu.txt`); saved/imported names of the previously bundled font are recognised by hash
  (`rustphp_settings::font_names`) and migrated on load.
- About: trademark notice removed; new Third-party licences section (DejaVu, Noto Emoji, PHP runtime stubs licence +
  provenance from the stubs archive). All 7 locales updated.
- Tests name stub attributes via `rustphp_index::php::stubs::expand_stub_names`; UI uses `php_names::{BUNDLED_STUBS,
  is_stubs_dir}`; scheme reference data and highlight fixtures (`reference-263.7307.117-*`) re-pinned.
- Editor top line now tolerates half-pixel scroll rounding (exposed by the new font's fractional line height).
- Checks: rustphp-ui 2225 + integration, i18n 20, settings/highlight/cli suites pass (`--no-default-features`);
  `cargo check -p rustphp-ui --features python --tests` clean. Repo-wide grep for the vendor names: 0 in content and paths.
