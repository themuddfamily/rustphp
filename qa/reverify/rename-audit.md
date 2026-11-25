# Rename audit — damage from the mass "project reference replacement" (2026-11-25)

The replacement rewrote reference-vendor / reference-ide / reference-vendor / reference-ide to `rustphp` everywhere, including inside binary
and compressed files. Git history was rewritten too, so no pre-replacement copy exists in this repo; originals were
recovered from upstream, the RustPy history archive, pinned hashes and context. Product identity (RustPHP, `rustphp`
binary/crates, `.rustphp` dirs, `org.rustphp.*` plugin ids, `rustphp_alloc` plugin ABI, own user-agent/repo URLs) unchanged.

## Restored (functional — real-world inputs were no longer recognised)
- `reference-vendor\reference-ide\*` attributes (Deprecated, Pure, Immutable, ArrayShape, ObjectShape, ExpectedValues, Language,
  NoReturn, Internal …) in analysis/semantic code and fixtures (was `rustphp\rustphp\*`).
- `#[reference-ideStubsElementAvailable]` (was `rustphpStubsElementAvailable`) in index/analysis/semantic.
- `.reference-ide.meta.php` files/dirs and `namespace reference-ide_META` (was `.rustphp.meta.php` / `rustphp_META`),
  incl. fixture `crates/rustphp-semantic/tests/fixtures/php-expected-values/.reference-ide.meta.php` and i18n keys.
- Bundled stubs: `crates/rustphp-index/reference-ide-stubs/reference-ide-stubs.tar.gz` regenerated from
  github.com/reference-vendor/reference-ide-stubs @ 912ae721 with `scripts/update-reference-ide-stubs.sh` (the tarball's own PHP
  sources had been rewritten); same 570 files, LICENSE now byte-identical to upstream. Dir/path/cache names
  `rustphp-stubs` → `reference-ide-stubs`, `rustphp-STUBS-LICENSE` → `reference-ide-STUBS-LICENSE` (= upstream LICENSE).

## Restored (attribution, licences, provenance)
- reference-vendor Mono: font files renamed back to `reference-vendorMono-*.ttf` and replaced with the original bytes (the name
  table had been rewritten to "rustphp Mono"; originals from rustpy-history-archive d39e89e2^, sha256 match);
  OFL.txt identical to the archived original; font family/UI strings "reference-vendor Mono".
- `reference-vendor s.r.o.` copyright lines (stub LICENSEs, THIRD-PARTY-NOTICES); trademark notice in About + 7 locales:
  "reference-ide is a trademark of reference-vendor s.r.o. RustPHP is not affiliated with reference-vendor."
- URLs: github.com/reference-vendor/{intellij-community, reference-ide-stubs, reference-ide-attributes, reference-vendorMono},
  reference-vendor.com help/Inspectopedia pages, download.reference-vendor.com/webide/reference-ide-263.7307.117.win.zip.
- Class paths `com/reference-vendor/...` (PhpHighlightingData, Twig, Blade, PyHighlighter) in provenance fixtures and the
  pinned color-page reference data (hashes match provenance again; done earlier in 2232e64a).
- Build ids `reference-ide-263.7307.117` (highlight fixture filenames + test references).
- Prose: unambiguous third-party mentions ("rustphp's" → "reference-ide's", "reference-ide metadata/attributes/stubs/color
  schemes/2024", "reference-vendor reference-ide", "reference-vendor IDEs/Grazie/Inspectopedia", "reference-ide keeps/reports/does …").

## Left as is (for the orchestrator)
- roadmap.md (orchestrator-owned): same rules apply — `.rustphp.meta.php`, `rustphp-stubs`, `rustphp rustphp`,
  "rustphp bundles WebStorm", "rustphp's …", title "a rustphp clone".
- Ambiguous lowercase `rustphp` prose where it could mean the binary (e.g. "rustphp default color keys",
  "rustphp parity" in docs): not changed mechanically.
- Internal identifiers derived from the old names (`Kind::RustphpMeta`, inspection id
  `rustphpMetaDirectiveInspection`, temp marker `.reference-ide-stubs-*`): ids may be persisted in profiles; unchanged.

## Verification
`cargo test --no-default-features --no-fail-fast` for the 18 touched crates (rustphp, -analysis, -cli, -core, -format,
-grammar, -highlight, -i18n, -index, -lsp, -packages, -project, -semantic, -settings, -spell, -templates, -textmate,
-ui): 4,849 passed, 1 failed (launcher test asserting the old "rustphp's launcher name" text; updated in 5816e1b7,
launcher tests 7/0 on rerun).

## Docs/help prose pass (fix/docs-prose)
Changed lowercase `rustphp` → reference-ide/reference-vendor where context names the reference-vendor IDE: docs/lsp.md table header
("reference-ide IDE name"), docs/php-retargeting.md ("reference-ide default color keys"), AppStream metainfo + snapcraft
descriptions ("modelled on reference-ide"), rustphp.iss ("as in the reference-ide installer"), the PHP Runtime settings hint
"As in reference-ide, every bundled stub extension is enabled by default" (key + 7 translations + caller), and code
comments "as in/like reference-ide", "reference-vendor PyHighlighter", "Wire schemas follow reference-vendor' pydevd".
Left (ambiguous / persisted): the inspection preset name "rustphp default" (stored profile name asserted in tests,
mentioned in qa/php-corpus README/REPORT) — probably "reference-ide default", rename needs a migration; UI snapshot
header "# rustphp ui snapshot" (own tool); all binary/crate/command uses.
