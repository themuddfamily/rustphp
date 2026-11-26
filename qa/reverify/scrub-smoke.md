# Post-scrub GUI smoke (binary from main 94b1380f, 2026-11-26)

Xvfb via `scripts/smoke.sh`, no cargo build; every screenshot inspected. Tiny Composer project (PSR-4 `App\`).

| Check | Result |
|---|---|
| Editor in DejaVu Sans Mono | PASS. PHP file renders in the bundled font: italic for PHPDoc, comments and constants; bold/regular faces in the Font page preview; no tofu. The preview's mixed-script line (CJK, Arabic, Hebrew, Thai, Devanagari, Greek) is drawn through the system fallbacks. |
| Old bundled font name migrates | PASS. A temp `settings.json` naming the previously bundled family (assembled in a shell variable, not committed) opens with Editor › Font = "DejaVu Sans Mono (bundled)", no "not installed" warning; the saved file now holds `"font_family": "DejaVu Sans Mono"`. |
| Scroll restore | PASS. `long.php` opened at line 120 in one run; reopened in the next run (no `--goto`) at the same top line 84 and caret 120:1. |
| About › Third-party licences | PASS (content). DejaVu (Bitstream/GNOME notice), Noto Emoji (OFL) and the PHP runtime stubs licence (Apache-2.0, end of licence visible) with provenance from the archive. The scroll viewport was only ~60 px tall: fixed in a9b650ef (`min_scrolled_height`), not re-smoked (needs a rebuilt binary). |
| `.rustphp.meta.php` | PASS. `override(\App\Factory::make(0), map(['' => '@']))` types `Factory::make(Mailer::class)` as `Mailer` (inlay hint) and completion on `$mailer->` offers `send (string $to): bool`. |
| Vendor `#[Deprecated]` in user code | PASS. With the attribute imported from the vendor namespace (written to a temp file from shell variables), the `legacy()` call is struck through and counted as 1 warning; `modern()` is not. |

Help text: PHP-only builds now list PHP Console/Composer and the PHP settings pages instead of the Python tool
windows (a9b650ef; test `help_lists_the_tool_windows_of_this_build`).
