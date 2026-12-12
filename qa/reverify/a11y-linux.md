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

## Follow-up 2026-11-26: full Orca re-run on main 94b1380f (menus, text bounds/words, graceful AT-SPI)
Headless setup as before: Xvfb, `dbus-run-session`, a private `XDG_RUNTIME_DIR`, and Orca 46.1 speaking into a null sink.
The harness enables `menus.appearance.menu_mnemonics` in its private config so Alt+F can be tested. One attempt timed out
before Orca registered (load average 45 from other builds); the retry is reported below. The AT-SPI tree has 104 nodes and
0 unnamed interactive nodes.

| Item | Result | Evidence |
|---|---|---|
| Original 27 steps (editor caret, typing echo, tree, tabs, Settings, notification, combo name/value, Go to Line trap) | PASS | All pass on the retry. In the first, loaded attempt the Language combo was correct in AT-SPI (focused, named "Language", value "System default (English)"), but Orca only spoke "tab" within the timeout. |
| Menu bar / menu item roles | PASS | 1 menu bar, 11 menu items. |
| EXPANDABLE / EXPANDED | PASS | File is EXPANDABLE and not EXPANDED while closed, EXPANDED when open. Orca says "File expanded Alt+F" and "Emacs collapsed". |
| Shortcuts as key bindings, spoken | PASS | Save's key binding contains `<Control>s`. Orca says "New File… Ctrl+Alt+Insert." and speaks Save with Ctrl+S. |
| F10 | PASS | "File menu", "New Project…": focus is on the first entry. |
| Alt+F (mnemonics on) | PASS | "File menu", "New Project…". |
| Up/Down | PASS | Down gives "New File… Ctrl+Alt+Insert.", Up goes back to "New Project…". |
| Right/Left between top-level menus | PASS | Right on an item gives "Edit menu, Emacs collapsed" (Edit EXPANDED, File not). Left reopens File. |
| Submenu Right/Left | PASS | Right on "Manage IDE Settings" gives "expanded, Manage IDE Settings menu, Settings for New Projects…". Left returns to the opener ("collapsed"). |
| Escape innermost, then menu | PASS | In the submenu, Escape returns to "Manage IDE Settings" with File still EXPANDED. Escape again closes File with the focus on File ("File collapsed Alt+F"). |
| Second Escape returns to the editor | FAIL | With the focus on the File opener after the menu closed, Escape leaves the focus on the window frame; the editor gets nothing. Fix: remember the focus that was active before a keyboard-opened menu and restore it on Escape from the bar (or when the menu closes). |
| Editor Document text and lines | PASS | `<?php\n`, `const VALUE = 42;\n`; caret offset reported. |
| Word navigation, operators split | PASS | WORD granularity: `<?`, `php`, `const`, `VALUE`, `=`, `42`, `;`. |
| Flat review reads the source | FAIL | Orca does find the document zone, but the debug log shows `Range 6-24 ... has rect (x:-1, y:-1, width:-1, height:-1)`, so it speaks "blank". Cause: the editor text runs set bounds and character positions/widths but no `text_direction`. accesskit_consumer `Range::bounding_boxes` returns nothing without it, so `GetRangeExtents` is INVALID. Fix (editor text owner): set `TextDirection::LeftToRight` on the runs (or the Document). |
| Missing session bus does not panic | PASS | `DBUS_SESSION_BUS_ADDRESS` set to a nonexistent socket in a private runtime dir: one warning, "Accessibility (AT-SPI) unavailable, continuing without it: no D-Bus session bus: …No such file or directory". No panic, and the IDE rendered (screenshot checked). |
| Stale AT-SPI bus (GUID mismatch) does not panic | PASS | In a private `dbus-run-session` with ScreenReaderEnabled on, `AT_SPI_BUS_ADDRESS` pointed at the live private socket with a wrong guid: one warning, "connecting to the AT-SPI bus: D-Bus handshake failed: Server GUID mismatch …". No panic, and the IDE rendered normally (screenshot checked). The user's session bus and `/run/user/0/at-spi` were not touched. |

Nit: menu items without a shortcut keep a trailing space in their name ("New Project… "). `a11y::menu_item` strips the
shortcut but does not trim when there is none.

## Follow-up 2026-11-26: re-run on main 3ed62b11 (fix/a11y-followups)
Same headless setup: Xvfb, `dbus-run-session`, a private `XDG_RUNTIME_DIR`, Orca 46.1. Load average was 12–19 (other agents' builds).
Two full runs.

| Item | Result | Evidence |
|---|---|---|
| Second Escape returns to the editor | PASS (run 1) | In run 1, Escape from the File opener gave "escape, Line 1, column 1 … <?php, Source editor: util.php panel." with the focus on the editor. Run 2 failed: see the freeze-notice finding. |
| Flat review reads the source lines | PASS (run 2) | The text runs' extents are now valid (`Range 6-24 … rect (x:345, y:211, width:132, height:18)`). Orca speaks "Run actions for line 1 <?php" (gutter label plus source) and "pkg const VALUE = 42;" (the tree row on the same visual line plus source). Run 1 also spoke these, but the harness missed them: its speech parser did not handle multi-line `SPEECH OUTPUT` entries (fixed on this branch). |
| Menu sanity | PASS | Names are trimmed ("New Project…", "Settings for New Projects…"). F10, Alt+F, Up/Down, Right/Left, submenu, EXPANDED and spoken shortcuts all pass. In run 2 they passed up to the File-level Escape. |
| Original 27 steps | PASS | Both runs. |
| Word split, document text | PASS | As before. |

Finding (product bug, not fixed here): the "UI Freeze" notice in `crates/rustphp-ui/src/app/background.rs:432` uses
`.show_modal(...)`. Whenever the UI stalls (frequent under build load: 319 and 242 "UI Freeze" mentions in Orca's logs) it
becomes the modal layer, and every widget behind it loses the ability to hold focus. In run 2 it arrived just as Escape was
pressed in the File menu: the focus went to the window frame and Alt+1 could not refocus anything until the notice
expired. The same event ended Orca flat review in run 1. A transient informational notice should be modeless
(`show_modeless`) and must not take the keyboard. With that change, both items pass in a single run.

## 2026-12-12 — editor as an editable text control

The source editor is now an `entry` (AccessKit MultilineTextInput) that owns its text runs and selection; the
separate read-only Document child and the per-move caret announcements are gone. Orca 46.1, headless
(`qa/accessibility/orca_acceptance.sh`, debug build of fix/a11y-editor-edit-control), 65/65 steps, 103 nodes,
0 unnamed interactive:

- Focus: "Source editor: main.php entry <?php."
- Up/Down read the line ("function greet(string $name): string"), Left/Right the character ("p"), Ctrl+Left/Right
  the word passed ("function", "greet"; the modifier has to be held across the caret event, which the step list now does).
- Ctrl+End (a jump of more than one line): "Line 8, column 1" from the live region, after Orca's own "blank".
- Typing echoes `e`,`c`,`h`,`o`,`space`,`1`; BackSpace reads the deleted `1`.
- Leaving the editor (Alt+1) speaks only the tree row (the caret-position description is no longer set).
- AT-SPI Text on the focused entry: lines `<?php`, `const VALUE = 42;`, words `<?`, `php`, `const`, `VALUE`, `=`, `42`, `;`;
  flat review reads the source lines.

One earlier attempt failed the Appearance combo name/value steps and passed them on the next two runs (the known
loaded-machine flake above).
The final code (2c493940c) passes 65/65 again.
