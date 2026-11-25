# Re-verification batch B — Editor (roadmap §1.1–§1.5)

Base: main 5ce26378 (suites), branch `verify/reverify-b` rebased on abd13c8a. Evidence:
`cargo test --no-default-features` — rustphp-ui lib 2202 pass / 1 fail (pre-existing
`scheme_php_pages::newest_confirmed_reference_resources_match_one_pinned_artifact`, row 303, not this batch),
rustphp-text 59+55 integration, rustphp-highlight 61+ integration all pass. After fixes: rustphp-ui lib
2209 pass / same 1 pre-existing fail; strict clippy (`-D warnings`, rustphp-ui + rustphp-settings, lib+tests) clean.
Xvfb smokes (scripts/smoke.sh, PHP project with a git change): s1/s2 (main binary), na/nb (fixed binary).

| Line | Row | Status | Evidence |
|---|---|---|---|
| 126 | Highlighting engine + scheme attributes | VERIFIED | `php_keys_import_and_export_through_icls`, `actual_icls_import_and_export_preserve_external_key_effects`, `template_data_languages_drive_php_highlighting`, rustphp-highlight scheme_editor_contracts; smoke s1 coloured PHP |
| 131 | Semantic (rainbow) highlighting toggle | FIXED+VERIFIED | Was Python-only (PHP locals uncoloured, smoke s2). Fix 580a37da: `php_scopes::rainbow_spans`; tests `rainbow_colours_locals_and_parameters_stably_by_name`, `php_semantic_highlighting_colours_locals_only_when_enabled`; smoke na: per-name colours |
| 132 | Line numbers, current line, caret row | VERIFIED | `caret_line_preference_roundtrips_*`, `php_caret_line_and_selection_keep_unicode_and_source_unchanged`; smoke s1 (numbers, line 24 highlighted) |
| 133 | Gutter icons | VERIFIED | `view::gutter_actions` (5), `php_gutter_uses_index_markers_and_versioned_quick_fixes_without_python_worker`, `bulb_requires_actual_fix_*`, `actual_override_and_implementation_destinations_use_semantic_identity`, fold marker tests (4); smoke s1: run icon, implements ↑, VCS bar, bulb |
| 134 | Error stripe + inspection widget | VERIFIED | `view::inspection_stripe` (3), `view::inspection_widget` (4); smoke s1 "1 errors · 4 warnings" + stripe marks |
| 135 | Indent guides, right margin, hard wrap | VERIFIED | `hard_wrap` (4) incl. `php_comments_and_phpdoc_wrap_*`, `guides_*`; smoke s1/s2 guides + margin line |
| 136 | Soft wrap, indicator, indent | VERIFIED | `soft_wrap` (9); smoke s2 line 47 wrapped |
| 137 | Whitespace, separators, method separators, breadcrumbs, CSS color preview | FIXED+VERIFIED | whitespace_marks (5), method_separators (3, PHP), color_preview (13), `actual_css_swatches_*`; smoke s2 dots + method rules. PHP breadcrumbs showed only the file name — fix 580a37da (native `Order › add()` + sibling menus); test `php_editor_breadcrumbs_show_enclosing_declarations`; smoke nb |
| 138 | Folding engine, regions | VERIFIED | `php_folding` (5: declarations/imports/docs/regions, HTML blocks), `text_folding` (4), fold_marker tests |
| 140 | Sticky lines | FIXED+VERIFIED | Was Python-only (view.rs gate). Fix 580a37da (+2d46e1b6 test): PHP headers from native scopes; `php_sticky_lines_pin_the_enclosing_class_and_method_headers`; smoke na shows `class Order` / method pinned |
| 141 | Inlay hints / Code Vision | VERIFIED | `inlay_hints_and_exit_points_in_a_php_editor`, `native_php_code_vision_tick_and_find_keep_working_without_python_analysis`, `php_inheritor_counts_*`; smoke s2 parameter-name hints |
| 144 | Caret styles, zoom, ligatures, fallback fonts | VERIFIED | caret (7), view_appearance (12), `ide_zoom_dispatch_preserves_editor_font_and_unsaved_document`, `without_ligatures_the_shaper_draws_plain_glyphs`; smoke s2 ligature `->`→`→` |
| 145 | Reader mode | VERIFIED | `reader_mode_regions_for_phpdoc_in_vendor_files`, `actual_reader_view_hides_comments_and_reveals_caret_line`, settings round-trips (12 tests) |
| 147 | Scrollbars, smooth scroll, beyond end | VERIFIED | `smooth_setting_controls_actual_wheel_and_keyboard_scroll_progression`, `horizontal_and_beyond_end_offsets_*`, `overview_hover_renders_*` |
| 148 | Matching brace/tag, current scope | FIXED+VERIFIED | brace/tag: `matching_brace`, `caret_on_a_directive_or_tag_matches_its_partner`. "Highlight current scope" was not implemented — fix b169e819: active indent guide of the block at the caret + Settings checkbox; `current_scope_follows_indentation_of_php_and_python_blocks`; smoke nb |
| 149 | Highlight usages (read/write) | FIXED+VERIFIED (GUI inconclusive) | PHP only highlighted exit points; Ctrl+Shift+F7 said "requires Python support". Fix 594589dd: native in-file occurrences with write detection; `php_caret_highlights_in_file_usages_with_write_access` (drives `php_editor_tick` + sticky action). Smoke nc did not show it; the shared binary was being rebuilt then, so re-smoke after merge |
| 151 | Virtual space, column selection, sticky selection | VERIFIED | virtual_space_tests (15), view_virtual_space (6), column_paste (8), `sticky_selection_extends_all_navigation_*` |
| 154 | Typing, indent/unindent, tabs | VERIFIED | indent_options, `custom_file_indent_overrides_editorconfig_*`, `dedent_strips_common_code_indentation` (67 matches) |
| 155 | Smart keys | VERIFIED | smart_keys (5), view_smartkeys (8), smart_end (6), `php_surround_*`, `php_paste_shifts_block_*`, `php_multiline_paste_indents_*`, camel humps |
| 157 | Multi-caret, extend/shrink, duplicate/join/split/move | VERIFIED | view_multicaret (3), word_selection (5), structure_moves (3), `php_join_merges_imports_*`, `multi_caret_delete_and_duplicate_*` |
| 159 | Line/block comments | VERIFIED | line_commands (6): `block_comment_wraps_and_unwraps`, `line_comments_in_more_languages`, `block_comment_on_a_declaration_inserts_phpdoc` |
| 161 | Case, sort/reverse/dedupe, indents, trim | VERIFIED | `sort_reverse_and_dedupe_lines`, `strip_trailing_spaces_and_convert_indents`, `copy_cut_whole_line_and_toggle_case`, `dedupe_includes_empty_lines_*` |
| 163 | Live templates + surround | VERIFIED | `php_live_template_insertion_retains_stops_and_undo`, `live_templates_merge_builtin_then_plugins_then_user`, `php_surround_chooser_wraps_statement_and_inline_html_with_one_undo` |
| 165 | Overwrite, DnD, hippie, kill ring, column edit, nav, read-only | VERIFIED | emacs (16), `hippie_complete`, `every_insert_shape_becomes_a_cell_block_in_overwrite_mode`, drag tests, read-only tests |
| 168 | Clipboard family | VERIFIED | clipboard_payload (5), rich_copy (2, PHP), column_paste, `multi_caret_typing_and_paste` |
| 169 | Copy Path variants | VERIFIED | `every_popup_variant_is_delivered_to_actual_clipboard_without_retargeting`, `inactive_php_editor_copy_reference_uses_its_own_symbol_fqn`, content-root tests |
| 175 | Find/replace bars | VERIFIED | editor find (19), `editor_preserve_case_replace_and_navigation`, `in_selection_replace_all_and_select_all_matches`, `incremental_search_extends_in_place`, go-to-line tests |
| 178 | Tabs, splits, windows, recent, switcher, history | VERIFIED | nav_history (10), recent files/locations/switcher tests, split/detached tests (`actual_split_actions_*`, `closing_tabs_in_split_groups_and_detached_windows`) |
| 179 | Non-text editors | VERIFIED | hex, image viewer, large file, SVG preview, Markdown, CSV/TSV, diff tests (129 matches), e.g. `actual_binary_hex_ascii_paint_*`, `real_large_file_worker_completes_shared_placeholder_*` |

Not covered by this batch: the pre-existing pinned-artifact failure (php-marker-map.json size 3507 vs 3467) belongs to row 303.

## Re-smoke on merged main eb6b9e37 (binary rebuilt by the orchestrator, no builds here)

Xvfb `scripts/smoke.sh`, fresh config, PHP fixture; caret via `--goto 20:36` on `$value` inside a `foreach`.

- Row 149, Ctrl+Shift+F7 (input script `key F7 ctrl shift`): WORKS natively. Status bar "3 usages highlighted
  (Esc to clear)" (the `as $value` declaration plus two reads), three usage marks on the error stripe at lines 19–21.
- Row 149, in-text highlight (caret move and sticky): NOT VISIBLE. Cause: PHP tokens are painted with the
  `PHP_SCRIPTING_BACKGROUND` text background (Darcula 0x232525, `rustphp-highlight/src/php_keys.rs:438`).
  It is drawn over the line-level layers, so it hides the identifier-under-caret rectangles (`editor/view.rs`,
  "usage highlights") and also the caret-row band under every token. The usages are computed (status bar, stripe)
  but hidden. Row 149 stays FIXED in logic but FAILS visually until that painting order is fixed (the background
  belongs below the caret row, selection and usage layers, or should not be painted in pure-PHP files).
- Row 140, sticky lines: VERIFIED. After a wheel scroll, `class Order` and the method header are pinned at the top.
- Row 137, breadcrumbs: VERIFIED. `Order.php › Order ⌄ › add() ⌄`.
- Row 148, current scope: VERIFIED. The `foreach` body guide (lines 20–22) is drawn in the active colour.

## Re-smoke after fix/php-bg-layering (main 9cd426a5, binary rebuilt by the orchestrator, no builds here)

Xvfb `scripts/smoke.sh`, fresh config, PHP fixture with `foreach ([$amount] as $value)` and two reads of `$value`.

- Row 149, caret move (`--goto 16:36` on `$value`): VERIFIED. `as $value` gets the write colour and both reads get
  the read colour (pixels 52,65,52 vs the code background 35,37,37).
- Row 149, Ctrl+Shift+F7: VERIFIED. Status "3 usages highlighted (Esc to clear)"; all three occurrences boxed in the
  text, three marks on the error stripe.
- Current-line band: VERIFIED over PHP code. On the caret line the band (50,50,50) now covers the token
  backgrounds (`$this` samples 50,50,50; before the fix it was 35,37,37 under every token).
- Selection over PHP code (Shift+Down ×2, Shift+End from 13:9): VERIFIED. A continuous selection band across lines
  13–15 including the tokens, status "(71 chars)".
- The PHP code background still shows under tokens on other lines (its colour where no higher layer covers it).
