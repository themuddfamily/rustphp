# Pinned PHPStan/Psalm native-query subset

These are real upstream test excerpts, not newly authored replacements. The
14-row `manifest.tsv` is the complete selected assertion set. Every row is
mandatory in `qa/tests/php_upstream_conformance.rs`; the harness independently
inventories the retained PHPStan `assertType` calls and Psalm assertion blocks,
then requires an exact one-to-one match. There are no ignored cases, expected
failures, unavailable-type skips or fallbacks to subtype compatibility.

- PHPStan `phpstan/phpstan-src` is pinned at
  `6ebd2d7ec07bbde57cb2811b236787e71ab49a51`. `array-shapes.php` is the complete
  upstream fixture (three assertions). `typehints-scalars.php` retains the exact
  original prefix through its eighth assertion and restores the original closing
  braces (eight scalar/nullable assertions). The seven later object-alias,
  callable and variadic assertions of that larger file are outside this declared
  excerpt, not dynamically skipped tests.
- Psalm `vimeo/psalm` is pinned at
  `5644045c9effe302f1b75ef1fa6b4d17157ef860`. `nestedAssignment` and
  `functionTemplateUnionType` retain their complete upstream `code` strings and
  complete assertion blocks (one and two assertions). Only the PHPUnit provider
  wrapper is removed. No assertion text is rewritten.

`PROVENANCE.json` records immutable raw URLs, original source SHA-256 digests,
selection locations and local fixture hashes. Both MIT licenses, including the
upstream copyright notices, are retained in `licenses/`.

The adapter constructs a native `PhpDb` from these text fixtures. PHPStan probes
inspect the original assertion expression. Psalm probes append inert variable
reads to observe the final environment, without changing any original statement.
An analysis-only declaration gives `PHPStan\Testing\assertType` a non-reference
signature; neither it nor any copied PHP is executed. Expected strings are parsed
through native PHPDoc types and compared structurally. Native collection append
history/cardinality wrappers are removed for the selected declared-shape checks.
For the three non-`===` Psalm scalar assertions only, literal scalar values are
projected to broad scalar IDs, matching the pinned Psalm trait's `getId(false)`
mode. No other type distinctions are erased.

This is a bounded source subset, **not** a claim to pass the complete PHPStan,
Psalm, PHP runtime, PHP language specification or upstream test suites. The
harness and all selected assertions are unexecuted source additions until the
central final-verification stage records results. A failure is a real subset gap
and must remain visible; do not delete or weaken expectations to claim success.
No new dependencies, PHP interpreter, framework installation, network operation or
upstream analyzer is needed when the harness runs.
