# Re-verification batch C (scratches/bookmarks … §2 inherited rows) — 2026-11-25, main 5ce26378

Run: `cargo test --no-default-features -p rustphp-{ui,templates,emmet,spell,grammar,format,analysis,search,refactor,highlight,textmate,project,packages,settings} --no-fail-fast`
from /root/rustphp: 4,048 passed, 1 failed (`scheme_php_pages::…pinned_artifact`, fixed below). Counts are passing tests
whose names match the row's keywords (total / PHP-Blade-Twig-specific). GUI: Xvfb `scripts/smoke.sh` on a PSR-4 PHP
project with src/Greeter.php (screenshot inspected).

| Line | Row | Status | Evidence |
|---|---|---|---|
| 182 | Scratches, Scratches and Consoles | VERIFIED | 11/1 tests (`php_scratch_is_offered_and_reopens_as_php_without_python`); node visible in smoke project tree |
| 184 | Bookmarks | VERIFIED | 22/2 (`php_project_tree_keeps_bookmarks_and_generic_file_moves`) |
| 185 | TODO patterns | VERIFIED | 17/6 (`php_todos_ignore_strings_and_vendor_…`, `php_todo_rules_…`); smoke: TODO/FIXME in `//` and PHPDoc coloured |
| 186 | Spell checking | VERIFIED | 30/8 + rustphp-spell 49 unit tests; smoke: typo in PHPDoc underlined |
| 190 | Grammar checking | VERIFIED | 28/1 + rustphp-grammar 7 (`php_comments_keep_unicode_ranges_and_ignore_code_html_and_tags`) |
| 191 | Language injection | VERIFIED | 41/35 (`php::injections::*`); smoke: preg_match regex literal injected |
| 196 | Parameter Info | VERIFIED | 7/3 (`php_native_parameter_info_survives_without_python_lookup`) |
| 198 | Quick Doc/Definition, bulb … | VERIFIED | 6/4 (`native_php_hover_keeps_signature_documentation_and_history`); smoke: intention bulb |
| 200 | Code style on typing/paste, EditorConfig, encoding … | VERIFIED | 111/14 |
| 203 | Live Templates engine | VERIFIED | 44/15 (`all_bundled_php_templates_expand_with_valid_caret_and_tab_stops`, `php_surround_templates`) |
| 208 | Postfix engine | VERIFIED | 7/6 |
| 210 | Emmet | FIXED+VERIFIED | rustphp-emmet 40 + UI 5; worktree UI copyright/emmet/file-template/save-action run 39/0 incl. new `php_file_expands_emmet_in_inline_markup_but_not_in_php_code` (no PHP test existed) |
| 216 | File and Code Templates | VERIFIED | 44/23 (`php_class_with_namespace_parent_and_interfaces`, `php_enum_interface_trait_and_tests`) |
| 221 | Copyright / Update Copyright | FIXED+VERIFIED | `.php` was refused ("unsupported file type"). Now notice goes after `<?php`, `#[attributes]` never owned; settings copyright suite 15/0 incl. `php_notice_follows_open_tag_keeps_attributes_and_is_idempotent` |
| 222 | "New" menu | VERIFIED | 5 + `new_php_class_creates_the_psr4_file_and_opens_it`, `new_project_starts_with_php_types_in_both_feature_modes` |
| 299 | Bundled languages | VERIFIED | 295/101 incl. `bundled_language_paths_reach_actual_editor_highlighting` |
| 300 | TextMate bundle import | VERIFIED | 34/2 + rustphp-textmate 59 (`php_blade_and_twig_fall_back_to_the_bundled_grammars`) |
| 301 | Rainbow / matching braces | VERIFIED | 24/16 |
| 302 | Color scheme editor | FIXED+VERIFIED | 43/18; pinned PHP color-page reference data had `com/reference-vendor/` rewritten to `com/rustphp/` by the project-name replacement (hash mismatch). Restored; `scheme_php_pages` 12/0 |
| 314 | Completion UI framework | VERIFIED | 42/11 |
| 323 | Postfix+templates in lookup; statement completion | VERIFIED | `php_action_completes_function_body_and_statement_with_one_undo`, `statement_completion_postfix_reference_and_paste_imports` |
| 326 | Inspection infrastructure | VERIFIED | 146/69 + analysis tests/inspection_infrastructure.rs |
| 379 | Intention framework | VERIFIED | 94/92 |
| 399 | Navigation framework | VERIFIED | 285/111 + rustphp-search 32 |
| 415 | Refactoring infrastructure | VERIFIED | 38/9 + rustphp-refactor 194 |
| 448 | Code style settings model | VERIFIED | 87/26 |
| 451 | Reformat dialogs, format on paste/typing | VERIFIED | 6/5 + rustphp-format 154 |
| 461 | External formatter framework | VERIFIED | 8/6 |
| 465 | Rearrange, Cleanup, indent detection … | VERIFIED | 11/6 |
| 509 | Vulnerable dependencies | VERIFIED | 18 (`vuln::*`, `composer::audit::*`, `vulnerability_check_finds_a_vulnerable_lock`) |
| 512 | Project structure | VERIFIED | 26/9; smoke: src "Sources Root · App\", tests "Test Sources Root" |
| 516 | New Project wizard | VERIFIED | 6/2 (`php_only_build_project_files_and_new_project_defaults_have_no_python`) |

Out of scope, noticed: the project-name replacement also rewrote upstream URLs, e.g. `github.com/reference-vendor/intellij-community`
→ `github.com/rustphp/intellij-community` in crates/rustphp-highlight/src/python_keys.rs and the reference-vendor-attributes
link in rustphp-semantic object_shape_tests.rs, plus `rustphp-263.7307.117-defaults.provenance.json` fixture owners.
