# PHP quality corpus

`REPORT.md` is the latest summary of the PHP corpus runner
(`crates/rustphp-analysis/examples/php_corpus.rs`). For each corpus root the runner:

- builds the project index (Composer autoload, vendor packages, rustphp-stubs) once cold
  and once warm, from the persisted index;
- parses every indexed project/vendor PHP file (or an even sample with `--limit`);
- runs type inference over every function and method body, and counts the member
  receivers (`$x->…`) whose class type is known;
- runs the native PHP inspections and counts problems per inspection;
- formats every file with the PSR-12 preset and checks that the result is idempotent and
  structurally identical to the input.

The corpora are not part of the repository (no third-party code is checked in). The
report was produced from local checkouts: Laravel/Symfony through Composer, WordPress and
Drupal. Regenerate it with the shared resource caps (`cg` sets `RAYON_NUM_THREADS`):

```sh
cg run -p rustphp-analysis --example php_corpus -- \
  --corpus laravel+symfony=<dir with composer.json and vendor/> \
  --corpus wordpress=<wordpress dir> --corpus drupal=<drupal dir> \
  --cache <tmp dir> --out qa/php-corpus/REPORT.md --limit 3000
```

Set `RUSTPHP_CORPUS_SHOW=PhpUndefinedMethodInspection` to print up to 60
sample locations for that inspection while checking a corpus. Regenerate
`REPORT.md` after changing inspection behavior; the current report is not
verification evidence for newer code until regenerated.

This is not the million-line performance project (that stays deferred to final
verification).

The separate parser AST/CST golden CI hook is documented in [GOLDEN_CI.md](GOLDEN_CI.md). It is dispatch-only and does not run this analysis/performance corpus.
