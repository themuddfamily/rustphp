# PHP parser golden CI

`.github/workflows/php-golden.yml` is an executable **dispatch-only** gate. It has
no push, pull-request or scheduled trigger; the existing disabled workspace CI
recipe stays disabled. Nothing in this change dispatches CI. Final execution
and verification remain deferred until the operator chooses to run it.

Each dispatch runs the 21 committed nikic/php-parser AST fixtures and verifies
byte-identical CST round-trips through
`cargo test -p rustphp-syntax --no-default-features --example php_golden`.
`golden-fixtures.json` pins the source/oracle/normalizer hashes and the oracle's
nikic/php-parser v5.9.0 commit `9e33da9553fe7786f0962b35f4e4ecf01be89def`.
The fixed gate requires no PHP runtime, Composer install or remote corpus.
Rust is pinned to 1.95.0; Cargo uses the committed lock file.

The runner inherits affinity to at most two allowed CPU cores, nice level 10,
two Cargo jobs, two Rayon workers and two test threads. Checks run serially and
reuse one Cargo target directory. All temporary files live beneath the existing
`RUSTPHP_TMP_ROOT`, never in another top-level RustPHP temporary folder.

Source/manifest validation without Cargo, PHP or network:

```sh
scripts/qa/php-golden.sh --check-inputs
```

After deferred verification is authorized, run the same fixed gate locally with
`scripts/qa/php-golden.sh`. Set `RUSTPHP_TMP_ROOT` to an existing temporary root
(default `/tmp/rustpy-work`). Linked worktrees automatically reuse the main
checkout's target; an explicit `CARGO_TARGET_DIR` remains authoritative. `--install-toolchain` explicitly provisions the pinned toolchain; CI
passes that flag. Local use otherwise expects Rust 1.95.0 already installed.

## Optional larger corpus

A dispatch can also supply `corpus_url` and `corpus_sha256`. Both are required
together. The URL must be HTTPS; the SHA-256 pins the complete tar.gz archive.
There is no default download, package installation, corpus generation, excluded
file list, performance measurement or million-line workload.

Prepare the corpus outside CI with nikic/php-parser **v5.9.0 at the pinned
commit**, using the committed
`crates/rustphp-syntax/examples/support/php/nikic_dump.php` and PHP's mbstring
extension. The oracle generator chooses its newest supported PHP grammar.
Record that dependency and every upstream corpus's immutable commit in the
manifest below. php-src PHPT inputs must first be extracted into `.php` sources;
include only nikic-accepted UTF-8 sources. Preserve omitted/rejected/non-UTF-8
counts in the bundle's provenance notes, since this parity gate does not prove
coverage of those inputs.

The archive root contains `manifest.json`, an oracle JSONL and source files.
Every oracle `path` is relative to that root. Every source must have exactly one
accepted (`"ok": true`) AST record and an SHA-256 entry; empty corpora, missing
files, unexpected records and silently skipped sources fail before comparison.
For example (replace the placeholder hashes/revisions with actual values):

```json
{
  "format": "rustphp-php-golden-bundle-v1",
  "oracle": {
    "package": "nikic/php-parser",
    "version": "v5.9.0",
    "source_reference": "9e33da9553fe7786f0962b35f4e4ecf01be89def",
    "path": "nikic.jsonl",
    "sha256": "<64 lowercase hexadecimal digits>"
  },
  "corpora": [{
    "name": "php-src accepted tests",
    "source_url": "https://github.com/php/php-src",
    "source_reference": "<40 lowercase hexadecimal digits>",
    "notes": "Record extraction method and omitted/rejected/non-UTF-8 counts"
  }],
  "sources": {
    "sources/example.php": "<64 lowercase hexadecimal digits>"
  }
}
```

`scripts/qa/php_golden_bundle.py` builds such a bundle reproducibly from
pinned checkouts (`--corpus NAME=URL@REVISION:DIR`, repeatable): it copies the
UTF-8 `*.php` sources, runs the committed dumper with the pinned nikic install,
omits and counts rejected files, writes the manifest and a deterministic
archive, and prints its SHA-256. The hook can be exercised end to end without
uploading anything by serving the archive from a loopback HTTPS server whose
self-signed certificate is trusted for that run only (`SSL_CERT_FILE`).

Use a gzip tar archive with ordinary files/directories only, relative paths and
no symlinks/hardlinks/devices. Limits: 128 MiB compressed, 256 MiB expanded and
50,000 declared sources. The archive is treated as data: CI never runs its PHP,
Composer hooks or included scripts. Downloaded corpus and rewritten oracle are
removed when the runner finishes, including failure. Provenance remains in CI
logs, alongside the pinned archive checksum supplied in the dispatch.

The existing standalone `php_golden` driver reports differences but does not
return failure for them. `scripts/qa/php_golden_ci.py` makes its summary a strict
gate: every declared file must match, with zero lossy CSTs, lowering failures,
parser rejections, mismatches or skipped files. A missing/ambiguous summary also
fails. The fixed Rust test is assertion-based and is gated directly.

## Local end-to-end run (2026-11-07)

`scripts/qa/php-golden.sh --corpus-url https://localhost:18443/… --corpus-sha256 9bf2e7a4…8e9f`
ran as CI would (Rust 1.95.0, two CPUs, nice 10) against a bundle built with
`php_golden_bundle.py` from laravel/framework v13.40.0
(`1449bf241017087fbd38c118ecaabef3f6797fdc`) and the php-src php-8.5.12 PHPT
`--FILE--` sections (`136e049ac10b032c83018e65b63b6df858943750`), served from a
loopback HTTPS server trusted through `SSL_CERT_FILE`: the 21 fixed goldens
passed and 23,558/23,558 corpus files had identical ASTs with zero lossy CSTs,
lowering failures, rejections or skips (178 nikic-rejected and 108 non-UTF-8
php-src inputs omitted by the bundle and recorded in its notes). No workflow was
dispatched and nothing was uploaded.

## Remaining corpus work

The hook does not claim a new corpus run or replace deferred verification.
Larger Laravel/Symfony and php-src evidence in `roadmap.md` still requires a
reviewed, hash-pinned bundle and an actual authorized dispatch. WordPress,
Drupal, Magento and broad Packagist parity remain separate corpus coverage work.
PHPStan/Psalm inference conformance, inspection/formatter/refactoring corpora,
recorded debug/test protocol fixtures and performance targets are outside this
parser-only gate.

When changing a committed golden or normalizer, regenerate the oracle with the
pinned nikic dependency and update the corresponding SHA-256 entries in
`golden-fixtures.json` in the same reviewed commit. If fixture count changes,
update both `expected_files` and `fixed_goldens_match_nikic`'s assertion.
