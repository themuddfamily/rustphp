# Rename audit — damage from the mass "project reference replacement" (2026-11-25)

Superseded on 2026-11-26 by the user's decision that the repository names no third-party IDE vendor or product
(tracked text and paths). This file keeps the history in neutral terms: "the vendor" is the publisher of the
IDE that RustPHP is modelled on and of the bundled PHP stubs; "the vendor's IDE" is that product.

The replacement had rewritten the vendor's and the vendor's IDE's names to `rustphp` everywhere, including inside
binary and compressed files. Originals were recovered from upstream, the RustPy history archive, pinned hashes and
context. Product identity (RustPHP, `rustphp` binary/crates, `.rustphp` dirs, `org.rustphp.*` plugin ids,
`rustphp_alloc` plugin ABI, own user-agent/repo URLs) was unchanged.

## Restored on 2026-11-25 (functional — real-world inputs were no longer recognised)
- The stubs' PHP attribute namespace (Deprecated, Pure, Immutable, ArrayShape, ObjectShape, ExpectedValues, Language,
  NoReturn, Internal …) and the stubs' element-availability attribute in analysis/semantic/index code and fixtures.
- Meta files and their namespace (now `.rustphp.meta.php`, per the 2026-11-26 decision).
- Bundled stubs archive regenerated from upstream @ 912ae721 (the archive's own PHP sources had been rewritten);
  same 570 files, LICENSE byte-identical to upstream.

## Restored on 2026-11-25 (attribution, licences, provenance)
- The previously bundled monospace font files and their OFL notice (now replaced by DejaVu Sans Mono).
- Vendor copyright lines in the stub LICENSE and THIRD-PARTY-NOTICES; a trademark notice in About + 7 locales.
- Upstream URLs, class paths in provenance fixtures and pinned color-page reference data (hashes match provenance
  again; 2232e64a), build ids in highlight fixture file names, and unambiguous third-party prose.

## 2026-11-26 vendor-name removal (scrub/packaging-docs and sibling branches)
- Licence texts that must name the vendor travel inside the stubs archive; `packaging/update-notices.py --packaged`
  reproduces them in every package's THIRD-PARTY-NOTICES.txt; the tracked notices only point at the archive.
- Prose, descriptions and launcher wording are neutral; the `pstorm` launcher shim keeps its name.

## Verification (2026-11-25 restore)
`cargo test --no-default-features --no-fail-fast` for the 18 touched crates: 4,849 passed, 1 failed (a launcher test
asserting old text; updated in 5816e1b7, launcher tests 7/0 on rerun).

## Left for the orchestrator (2026-11-25)
- Ambiguous lowercase `rustphp` prose where it could mean the binary, and the inspection preset name "rustphp
  default" (a stored profile name asserted in tests; renaming needs a migration).
