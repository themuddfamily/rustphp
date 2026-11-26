# PHP quality corpus

`REPORT.md` is the latest summary of the PHP corpus runner
(`crates/rustphp-analysis/examples/php_corpus.rs`). For each corpus root the runner:

- builds the project index (Composer autoload, vendor packages, bundled PHP stubs) once cold
  and once warm, from the persisted index;
- parses every indexed project/vendor PHP file (or an even sample with `--limit`);
- runs type inference over every function and method body, and counts the member
  receivers (`$x->…`) whose class type is known;
- runs the native PHP inspections and counts problems per inspection under the
  "rustphp default" profile (`registry::enabled_by_default`): opt-in inspections such
  as missing doc comments, Yoda conditions or missing `declare(strict_types=1)` are not
  counted, so the totals stay comparable across runs as inspections are added; the
  number of dropped problems is reported per corpus, and `--inspections all` counts
  every registered inspection;
- formats every file with the PSR-12 preset and checks that the result is idempotent and
  structurally identical to the input.

The corpora are not part of the repository (no third-party code is checked in). The
report was produced from local checkouts: Laravel/Symfony through Composer, WordPress,
Drupal and Magento (`git clone --depth 1 --branch 2.4.8 https://github.com/magento/magento2.git`,
then `composer install --no-scripts --ignore-platform-reqs`). The top-1000 Packagist parser corpus is fetched with
`python3 -I scripts/qa/php_corpus_prepare.py packagist --top 1000 --skip-failed --out <dir>`
(dist zips only, PHP and license files kept; failures are recorded in `PROVENANCE.json`) and run with
`php_syntax_corpus --list <file list>` (rustphp-syntax example), checking every reported file with `php -l`. Regenerate it with the shared resource caps (`cg` sets `RAYON_NUM_THREADS`):

```sh
cg run -p rustphp-analysis --features dev-examples --example php_corpus -- \
  --corpus laravel+symfony=<dir with composer.json and vendor/> \
  --corpus wordpress=<wordpress dir> --corpus drupal=<drupal dir> \
  --cache <tmp dir> --out qa/php-corpus/REPORT.md --limit 3000 \
  [--inspections default|all]
```

Set `RUSTPHP_CORPUS_SHOW=PhpUndefinedMethodInspection` to print up to 60
sample locations for that inspection while checking a corpus. Set
`RUSTPHP_CORPUS_TRACE=1` to print a `start`/`done` line per file with its phase
times and the peak RSS so far (to find a file that hangs or explodes), and pass
`--only <path substring>` to check only matching files. Run the built example
binary directly (not through the Cargo wrapper, which holds the shared build lock)
under `nice`, `taskset`, `RAYON_NUM_THREADS` and a `ulimit -v` memory cap. Regenerate
`REPORT.md` after changing inspection behavior; the current report is not
verification evidence for newer code until regenerated.

This is not the million-line performance project (that stays deferred to final
verification).

The separate parser AST/CST golden CI hook is documented in [GOLDEN_CI.md](GOLDEN_CI.md). It is dispatch-only and does not run this analysis/performance corpus.
