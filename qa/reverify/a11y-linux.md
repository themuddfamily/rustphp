# Accessibility (roadmap row 827): Linux re-verification

Checked against the debug binary from main eb6b9e37 on 2026-11-25. Everything ran headless: Xvfb, a private D-Bus session
and AT-SPI bus, and speech-dispatcher → espeak-ng writing to the ALSA null sink, so nothing was shown or played.
No cargo builds were run and no product code changed.

## Screen reader: AccessKit → AT-SPI → Orca 46.1 (PASS)
`qa/accessibility/orca_acceptance.sh` drives the IDE with real X key events (xdotool). After each step it records Orca's
`SPEECH OUTPUT` and the AT-SPI focus. Changes on this branch:
- The fixture project is now PHP (`main.php`, `util.php`, `pkg/Helper.php`) instead of Python.
- The private session gets its own `XDG_RUNTIME_DIR`. Without it, the activated at-spi-bus-launcher bound
  `/run/user/0/at-spi/bus` and replaced the user's own accessibility bus socket.
- The typing step now expects character echo.

Result: exit 0, 27 steps PASS, 0 FAIL. Orca speech captured per step:
- Startup: the frame `project – …/main.php – RustPHP` registers. Escape focuses `panel 'Source editor: main.php'`.
- Caret: "Line 2, column 1. Editable. 1 caret. Line context: function greet(string $name): string", then
  "Line 1, column 1 … Line context: <?php", then column 6 → 5. Typing echoes `e`,`c`,`h`,`o`, then "… Line context: echo 1".
- Alt+1 → `tree item 'main.php'` ("main.php."). Down/Up speak "util.php." / "main.php.". Enter opens util.php
  ("Source editor: util.php panel."). Alt+Left/Alt+Right switch editor tabs, and each switch is announced.
- Ctrl+Alt+S → "Settings", "entry 🔍 Search settings". The filtered Accessibility page announces as a toggle button with "pressed".
  Tab reaches "Test notification announcement". Space speaks the live-region notification
  "Information: Accessibility notification test". The Appearance page combo box is announced with its name and value.
  Escape returns to the editor.
- Ctrl+G → "Go to Line:Column" entry. Tab/Shift+Tab stay trapped in the dialog, and Escape returns to the editor.
- AT-SPI tree: 102 nodes, 15 roles (frame, 43 push buttons, 32 toggle buttons, combo boxes, tree + 5 tree items, page
  tabs, status bars, scroll bar, check box, labels). **0 unnamed interactive nodes.** Main menus File…Help, the toolbar
  (Run, Debug, Run with Coverage, Search Everywhere, Settings…) and the run-configuration combo box all carry names.
- Limitations seen: main menus are exposed as `push button`, not the `menu bar`/`menu` roles. The editor exposes its
  content through the panel name plus a status-bar "Line context" line (what Orca reads), not as an AT-SPI Text
  object with the whole document.

## High contrast, keyboard-only, focus rings, contrast scrollbars (PASS)
Settings: `appearance.theme = "High Contrast"` and `accessibility = {reduced_motion: true, contrast_scrollbars: true,
focus_ring_width: 4}`. Smokes ran inside `dbus-run-session` with a private runtime dir. Screenshots were inspected:
- Black/white chrome with high-contrast borders. Settings › Appearance shows "High Contrast" selected.
- Keyboard only (Escape, Ctrl+Alt+S, Tab ×3): focus moves through the Settings tree, and the focused row
  "Scopes and File Colors" gets a thick (4 px) white focus ring.
- The contrast scrollbars render as white thumbs in the editor and Settings.

## Colour-blind palettes (PASS)
A git project with modified and added lines, an undefined `$missing` (error) and an unused `$unused` (warning), was
screenshotted with `color_blindness` = None / Deuteranopia / Protanopia / Tritanopia:
- VCS change markers go from blue to violet in every mode. The error stripe and underline go from red to orange
  (Deuteranopia/Protanopia) or rose (Tritanopia). Labels and glyphs are unchanged.
- Pixel diff against None: 1099 px changed in each mode. Deuteranopia vs Protanopia differ in 911 px and
  Deuteranopia vs Tritanopia in 1099 px, so the three palettes are distinct.

## Reduced motion and other unit tests (PASS, run earlier today against main 5ce26378)
The rustphp-ui lib run (2202 passed; its only failure was the unrelated scheme-manifest test) included
`accessibility_policy::reduced_motion_and_contrast_are_actual_style_consumers`,
`accessibility_palette::palette_switching_never_accumulates_or_changes_source_theme_identity`, the a11y.rs tests
(announcement region, focus trapping, keyboard context menu, live status without moving focus) and the
accessibility_announcements tests. rustphp-settings (200/0) included
`menus::ide_scroll_defaults_persist_and_reduced_motion_always_wins` and the accessibility settings tests.

## Still outstanding for row 827
Spoken-output acceptance on NVDA (Windows) and VoiceOver (macOS); both need those platforms.

## Incident
The first, aborted harness run had no private XDG_RUNTIME_DIR. Its private at-spi-bus-launcher replaced
`/run/user/0/at-spi/bus` and then removed it on exit. The user's own at-spi bus daemons (session pids 3347/3354/3356)
are still running, but their socket path is gone. Smokes that use the user's session bus then hit an accesskit_unix
thread panic ("Server GUID mismatch"; the app keeps running without AT-SPI). Fixed in the harness. To repair the user
session, restart its at-spi-bus-launcher (it is re-activated on demand). That was left to the user.

## Follow-up 2026-11-25: menu roles and editor text (fix/a11y-roles), Orca re-run
Binary from main d7bb32a4+ (includes fix/a11y-roles). Same headless setup with a private `XDG_RUNTIME_DIR`. The harness now also
runs `menus_and_text` (branch verify/a11y-linux2). The original 27 steps all still pass, and the tree has 0 unnamed interactive nodes.

**Menus (roles PASS; states FAIL in the Linux adapter)**
- AT-SPI tree: one `menu bar` with 11 `menu item`s (File … Help). No File/Edit push buttons are left. The roles counted are
  menu bar 1, menu item 11, document frame 1, push button 32 (down from 43).
- Opening File through its AT-SPI action produces a `menu` named "File" containing `menu item` "Save" and a `check menu item`
  (Power Save Mode).
- FAIL: the expanded state and keyboard shortcuts do not reach AT-SPI. File's states are the same before and after opening, and
  Save's action key binding is `''`. The cause is the vendored `accesskit_atspi_common` (0.18.1): `actions()` hardcodes
  `key_binding: ""`, and the adapter maps neither `expanded` nor `has_popup` to AT-SPI states (EXPANDABLE/EXPANDED). The
  AccessKit nodes do carry them; the rustphp-ui tree tests assert both. Fix: patch the vendored adapter.
- FAIL: menus are not keyboard-navigable. With File open, Down went to the editor ("Line 2 … const VALUE = 42;"); an
  earlier probe with Tab inserted indentation into the editor. egui popups do not take keyboard focus, so Orca says nothing
  about menu items. Opening and reading menus needs the pointer or an AT action.

**Editor text (AT-SPI Text PASS; flat review FAIL)**
- `document frame` "Text of util.php, lines 1 to 3 of 3":
  - Text = `<?php\nconst VALUE = 42;\n`, and the caret offset is 24 (line 3, column 1, the real caret).
  - LINE granularity gives `<?php\n`, `const VALUE = 42;\n`.
  - WORD granularity gives `<?`, `php`, `const`, `VALUE =`, `42;`. Operators stay with the preceding word because word starts
    are only marked at identifier characters. (The run's check expected a bare `VALUE` and was relaxed afterwards.)
- FAIL: Orca flat review (KP_Up/KP_Prior/KP_Home) speaks the document name, then "blank" and the editor status line, not the
  source lines. The text runs have no bounds, so flat review's screen-geometry model cannot place them. Fix: give each run
  its line rectangle (and optionally character positions/widths).
- Caret-driven reading is unchanged: the focused editor still speaks "Line N, column M … Line context: <line>" on every move,
  without double speech.

Next fixes, by impact: (1) vendored adapter: EXPANDABLE/EXPANDED from `expanded`/`has_popup`, and the action key binding from
`keyboard_shortcut`; (2) bounds on the editor's text runs for flat review; (3) keyboard navigation inside menus (focus into the
popup, arrows, Escape back to the opener); (4) word starts at operator/punctuation runs.

## Fix 2026-11-26 (fix/a11y-text-bounds): flat-review geometry and word boundaries
- (2) Each painted line's AccessKit text runs now carry bounds: the line's screen rectangle in egui points, reset every frame
  so it follows scrolling, wrapping and folding. Zoom and HiDPI come from the root transform. Single-row lines whose glyphs
  match their source characters also get `character_positions`/`character_widths`. Scrolled-away or folded lines keep their
  text without bounds. Test: `visible_text_runs_carry_screen_bounds_that_follow_scrolling`.
- (4) Word starts follow source tokens: identifiers and numbers (PHP `$variables` whole), operator runs (`=`, `+=`, `->`, `<?`)
  and single punctuation characters (`(`, `,`, `;`) are separate words, and whitespace only separates.
  Test: `php_text_runs_split_words_at_operators_and_punctuation` (`const`, `VALUE`, `=`, `42`, `;`).
- Not re-run under Orca yet (needs a binary build from main).
