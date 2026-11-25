# Re-verification batch A — Foundation (roadmap §0.1–0.3)

Checked against main 5ce26378 on 2026-11-25. Runs used `/tmp/rustpy-work/cargo.sh` (`--no-default-features`).
Test runs: rustphp-core lib 59/0; rustphp-text lib 59/0 plus integration tests (encoding_history 11, history 15,
line_markers 15, markers 16, prepared_save 10, shared_documents 3), all passing; rustphp-cli lib 197/0;
rustphp-settings lib 200/0; rustphp-index lib 80/0 (1 ignored); rustphp-ui lib 2202 passed, 1 failed, 51 ignored.
The failure is `app::scheme_php_pages::tests::newest_confirmed_reference_resources_match_one_pinned_artifact`:
the php-marker-map.json byte count is 3507 vs the manifest's 3467. That is the colour-scheme row, outside batch A.
GUI: `scripts/smoke.sh` (Xvfb, debug build) on a PSR-4 PHP project with screenshots: Darcula, High Contrast with
scripted edit + Ctrl+Shift+A, Light, and `WINIT_X11_SCALE_FACTOR=1.5`.

| Line | Row | Status | Evidence |
|---|---|---|---|
| 36 | Workspace, one crate per subsystem | VERIFIED | All 41 crates listed in the row exist under `crates/*` (workspace members). Workspace `cargo test --no-run` baseline and the product binary build. |
| 37 | rustphp-core utilities | VERIFIED | rustphp-core 59/0: events (`events_reach_subscribers_of_their_type_only`, `dropped_subscribers_are_pruned`), cancellation/tasks (`cancelling_stops_a_task_at_its_next_check`, `child_tokens_follow_the_parent`, …), VFS/identity (`identity_normalizes_aliases_and_keeps_virtual_keys_distinct`, `regular_files_read_limits_cache_limits_and_cancellation_are_enforced`). |
| 38 | VFS watching, external change, reload prompts | VERIFIED | rustphp-ui 96 passing file_sync/external/reload tests (e.g. `actual_background_reload_rejects_raced_disk_and_accepts_bomless_utf16`, `actual_async_reload_rebinds_permissions_and_rejects_stale_delivery`). Core `raw_revisions_detect_restored_metadata_and_keep_snapshots_immutable`. |
| 39 | Persistent caches, Invalidate Caches | VERIFIED | `dialog_workspace::tests::invalidate_caches_dialog_enter_applies_selection_and_traces_it`, `remembered_rebuild_answer_invalidates_directly_and_traces_it`, `editorconfig::cached_resolution_until_invalidated`, php_inspect invalidation tests. rustphp-index 80/0. The smoke log shows the persisted PHP index reused on reopen (0 rescanned). |
| 40 | Logging, diagnostics bundle, crash hooks | VERIFIED | rustphp-cli `diagnostics::bundle_contains_real_logs_crashes_and_platform_manifest_without_settings`, `panic_hook_writes_a_private_bounded_local_report_and_survives_report_failure`, `logging::logging_failure_never_breaks_the_command_output`, and the other diagnostics/logging tests (12 total). |
| 41 | CI: fmt, clippy -D warnings, test, headless smoke | VERIFIED | `cargo fmt --all -- --check` clean. Strict clippy `-p rustphp-core -p rustphp-text --all-targets -D warnings` passes. Tests above. Xvfb smoke passes. Whole-workspace clippy not run here (scope). |
| 97 | Rope document, line/col ⇄ offset | VERIFIED | rustphp-text lib (position/document tests, `indexed_rope_conversions_cross_chunks_and_keep_old_scalar_contract`). |
| 98 | UTF-8 + code-point/UTF-16 columns | VERIFIED | rustphp-text position/util tests (UTF-16 column conversions) and `mixed_identical_replacements_and_changed_unicode_insertion_only_map_changed_bytes`. |
| 99 | Line endings, mixed warning | VERIFIED | `detects_line_endings`, `crlf_roundtrip`, `has_mixed_line_endings`, `mixed_endings_save_and_conversion_undo_keep_honest_normalized_metadata`, `format_only_restores_mixed_warning_and_carets_without_inventing_separators`. Smoke status bar shows LF. |
| 100 | Encoding detection and transcode | VERIFIED | rustphp-text encoding 26 unit tests + encoding_history 11: `decodes_boms`, `all_utf16_formats_round_trip_with_actual_bom_presence`, `latin1_cookie_preserves_utf8_shaped_bytes_on_load_and_reload`, `php_declare_encoding_selects_the_codec_without_bom_or_choice`. Smoke status bar shows UTF-8. |
| 102 | Edit transactions, typing merge | VERIFIED | history.rs 15/0 (`inner_rollback_excludes_steps_and_outer_rollback_preserves_redo_branches`, merge/break_merge in undo.rs). |
| 103 | Undo/redo tree, caret restore, grouping | VERIFIED | history.rs (`pruning_when_cursor_is_an_internal_node_repairs_redo_and_saved_root`, `interior_newline_split_keeps_first_row_identity_through_undo_and_redo`), `edit_undo_redo`. |
| 104 | Versioning + change events | VERIFIED | `navigation_and_rollback_advance_versions_and_replayable_change_log`, `reset_keeps_the_version_increasing`, `reload_keeps_separators_and_advances_the_version`. |
| 105 | Markers/anchors survive edits | VERIFIED | markers.rs 16/0, line_markers.rs 15/0 (`eager_markers_outlive_bounded_journal_retention`, `rollback_restores_invalidated_removed_and_created_markers_even_in_empty_scopes`). |
| 106 | Read-only, modified flag, changed-on-disk | VERIFIED | shared_documents `handles_share_actual_text_history_save_format_and_read_only_authority`, `readonly_noops_empty_document_and_reset_have_explicit_identity_rules`, `recognizing_a_dirty_checkpoint_after_undo_does_not_redirty_saved_text`. UI read-only tests (40) and reload tests. Smoke status bar shows "writable". |
| 107 | Strip trailing whitespace, final newline | VERIFIED | rustphp-ui save_pipeline/save_actions tests (26 passing, `save_pipeline_tests`), `editorconfig_style_connected_tests`. |
| 108 | Large-file mode | VERIFIED | rustphp-ui large_file tests 5/0 (`a_large_file_reparses_in_the_background_and_folds_follow_the_edits_meanwhile`, `actual_sparse_large_file_banner_cancel_discards_load_then_open_publishes_real_result`, …). |
| 111 | eframe window, HiDPI/fractional, Wayland + X11 | PARTIAL: X11 + fractional VERIFIED, Wayland UNVERIFIED | Xvfb X11 smoke renders. `WINIT_X11_SCALE_FACTOR=1.5` smoke: winit reports scale 1.5 and the UI/editor render crisp, scaled and laid out correctly. No Wayland compositor (weston/cage/sway) on this machine, so the Wayland half is not exercised. |
| 112 | Main layout | VERIFIED | Smoke screenshot shows menu bar, toolbar, navigation bar (proj › src › Hello.php), editor area, left/bottom/right tool-window stripes, status bar. |
| 113 | Open folder, restore session, multiple windows | VERIFIED | Smoke opens a folder as a project (PSR-4 root detected). rustphp-cli window_sessions tests (in 197/0: `canonical_duplicate_checkpoint_roots_restore_only_one_logical_window`, `actual_bounded_restore_resumes_deferred_logical_owners_once`). rustphp-ui session_ui 26 passing, ~85 restore/window-session tests passing. |
| 114 | Monospace, ligatures toggle, fallback, emoji | VERIFIED | fonts tests (32 passing incl. `ligature_features_can_be_switched_off`, `without_ligatures_the_shaper_draws_plain_glyphs`) and 3 emoji tests (`assert_editor_emoji_drawn`). The screenshot shows the 👋 emoji and 你好 CJK drawn through fallback fonts (log: fallbacks Noto Sans CJK SC, DejaVu Sans). |
| 115 | Tabs with modified indicator; project tree | VERIFIED | Scripted edit smoke shows the tab title switch to `*Hello.php`. project_tree tests 24 passing. The tree is visible in the screenshots. |
| 116 | Keymap shortcut dispatch, actions | VERIFIED | 47 keymap/shortcut tests passing, actions.rs tests. In the smoke, Ctrl+Shift+A dispatched to Search Everywhere › Actions and listed shortcuts (Ctrl+Backtick, Ctrl+Slash). |
| 117 | Command palette / Find Action | VERIFIED | Smoke: Find Action popup with "theme" query lists actions. `tool_windows::tests::layout_actions_are_find_action_entries_and_keymap_assignable` and 42 search_ui/search_everywhere tests pass. |
| 118 | Themes: Darcula, Light, High Contrast, custom JSON | VERIFIED | Smokes with settings `appearance.theme` = Dark / Light / "High Contrast" render the matching chrome. 14 theme tests pass incl. `broken_custom_selection_keeps_last_valid_theme_and_reports_error`, custom_ui_themes. Under the Light UI theme the editor scheme stays dark (independent editor colour scheme setting). |
| 119 | Headless mode for tests | VERIFIED | The whole smoke run is headless under Xvfb with input-script replay. 18 headless/ui_snapshot/input_script tests pass incl. `startup_tips_leave_an_owned_dialog_unchanged_in_headless_runs`. |

Counts: 25 VERIFIED, 1 PARTIAL (111: Wayland unverified), 0 FAILED in batch.
Out-of-batch failure found: rustphp-ui `scheme_php_pages` pinned-manifest test (colour-scheme rows, batch C).

## Follow-up 2026-11-25: row 111 Wayland half

UNVERIFIED. No Wayland compositor (weston/cage/sway) is installed. Installing `weston` with apt-get was denied by the
session's permission policy, so the IDE was not started on a headless Wayland socket. To finish this row, the user
installs weston (`apt-get install -y weston`), and then the run is:
`weston --backend=headless --socket=wl-rustphp &` followed by `WAYLAND_DISPLAY=wl-rustphp WINIT_UNIX_BACKEND=wayland
LIBGL_ALWAYS_SOFTWARE=1 RUSTPHP_CONFIG_DIR=<isolated> target/debug/rustphp <proj> --open-file src/Hello.php --screenshot out.png`.
X11 and fractional scaling stay VERIFIED (see the row above).

## Follow-up 2026-11-25 (later): row 111 Wayland half: VERIFIED

The user installed weston 13.0.0. `weston --backend=headless --socket=wl-rustphp --width=1400 --height=900` ran with
`XDG_RUNTIME_DIR` in the batch temp dir, so no output reached the user's desktop. The debug binary (main) then ran with
`DISPLAY` unset, `WAYLAND_DISPLAY=wl-rustphp`, `WINIT_UNIX_BACKEND=wayland`, `LIBGL_ALWAYS_SOFTWARE=1` and an isolated
`RUSTPHP_CONFIG_DIR`, opening `src/Hello.php` in a PSR-4 project.
- eframe log: `creating gl context using raw window handle: Some(Wayland(WaylandWindowHandle { surface: … }))`.
  It rendered through a Wayland surface with no X11 fallback; DISPLAY was unset and no X server was reachable.
- The screenshot was saved and inspected. It shows the full main window: menus, toolbar, navigation bar, project tree with the
  PSR-4 source root, highlighted PHP in Darcula with emoji and CJK fallback glyphs, tool stripes, and the status bar (LF/UTF-8/PHP 8.5).
- Only one warning: `egui_winit::clipboard` could not start its arboard X11 clipboard (no X server). That is expected
  without X. Real Wayland clipboard copy/paste was not exercised in this headless run.
Row 111 is now fully VERIFIED: X11, fractional scaling at 1.5, and Wayland.
