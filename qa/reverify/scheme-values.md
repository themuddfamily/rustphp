# Colour-scheme values and colour-page samples (rows 127, 298, 303) — 2026-11-27

Source: the reference IDE's Linux archive, build 263.7307.117, downloaded from the vendor's official
download site with the user's approval (publisher SHA-256 verified), read for bundled colour-scheme data
only, then deleted. The IDE was not run; no code, icons or other assets were copied.

## Scheme values
The five scheme resources (platform default/dark scheme set, light theme, high-contrast theme, and the PHP
plugin's default and dark overlays) were extracted; all five match the SHA-256 values already pinned in
`crates/rustphp-highlight/tests/fixtures/reference-263.7307.117-defaults.provenance.json`.

Every row of `reference-263.7307.117-defaults.tsv` (69 keys × Darcula / IntelliJ Light / High Contrast = 207)
was checked against the scheme data, following each scheme's parent chain and the PHP overlays:
- 23 rows that the scheme data sets explicitly (directly or through `baseAttributes`): 23 match
  (foreground, background, font, effect, effect colour); 0 mismatches.
- 184 rows that inherit through a code-registered fallback (not readable from scheme data): every one equals
  the value of an explicitly defined key in the same scheme chain (foreground, bold, effect, effect colour;
  italic for static members and constants is added by the fallback, the background is the composed
  language background).
- Flagged items: PHP tags use each scheme's keyword colour (Darcula CC7832, Light 0033B3, High Contrast
  ED864A); light-theme constants 871094 italic (the scheme's constant/field colour); PHPDoc parameter and
  variable follow the PHP variable (Light 660000 from the PHP overlay, Darcula/High Contrast 9876AA);
  PHPDoc tags use the doc-comment-tag style (Light: underline 999999).
Result: no default differs; `php_keys.rs` and the fixtures are unchanged.

## Colour-page samples
`crates/rustphp-ui/src/app/scheme_php_pages/reference/` held verbatim copies of the reference IDE's colour-page
demo text (PHP/PHPDoc combined sample with markers, Blade and Twig samples). They are removed. RustPHP's own
samples (`scheme_php_pages/demo/`: php.markup.php, blade.blade.php, twig.twig) replace them; the
provenance keeps only attribute identities: the marker map, the English descriptor labels and
`demo_coverage`, the set of attributes the reference pages exercise when rendered (PHP/PHPDoc 50, Blade 6,
Twig 6). Test `own_samples_exercise_every_attribute_the_reference_pages_do` checks that each own sample
shows every attribute of that set.

## Tests
- rustphp-ui `scheme_php_pages`: 13/0 (incl. the coverage test, marker parsing, doc/DQL layers).
- rustphp-highlight: 68/0 (incl. the 207-row defaults comparison).
- `git grep -inI -E '<vendor names>'` and tracked paths: 0.
