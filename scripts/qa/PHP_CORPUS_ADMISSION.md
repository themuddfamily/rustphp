# Independent PHP corpus admission

`php_corpus_admission.py` creates valid-only roots for the existing native
`parser_sources` gate. It does **not** execute PHP from a corpus. It executes
only the explicitly configured PHP executable, lint mode, and the trusted,
provisioned nikic autoloader plus the repository's hash-pinned oracle helper.
No Composer invocation, installation, download or native parser execution is
performed by admission.

Run centrally after the current serial gate retires. The CLI enforces Linux
CPU affinity of at most two cores and nice priority 10; children inherit both.
Reuse the shared lock and an existing nested temporary parent. `--output` must
not already exist; failed runs retain evidence and cannot be overwritten.

```sh
cd /root/rustphp
flock -w 3600 /tmp/rustpy-work/cargo.lock \
  taskset -c 0,1 nice -n 10 python3 scripts/qa/php_corpus_admission.py \
  --php /usr/bin/php --extension mbstring \
  --autoload /tmp/rustpy-work/tmp/phpcorpus/tools/vendor/autoload.php \
  --manifest /tmp/rustpy-work/tmp/final-verification-20261030/corpus-prep/magento/membership.jsonl \
  --output /tmp/rustpy-work/tmp/final-verification-20261030/magento-admission-01
```

On Ubuntu-style PHP builds `-n` also drops shared core modules: pass
`--extension tokenizer --extension mbstring` (nikic needs the tokenizer
constants), otherwise every oracle group fails with `oracle_error`.

### Preparing pinned inputs

`php_corpus_prepare.py` produces the php-src and Packagist memberships below
from pinned downloads (data only; nothing is executed):

```sh
C=~/.local/share/rustphp-tools/corpora
python3 -I scripts/qa/php_corpus_prepare.py php-src \
  --ref 136e049ac10b032c83018e65b63b6df858943750 --out $C/php-src-8.5.12   # php-8.5.12
python3 -I scripts/qa/php_corpus_prepare.py packagist \
  --pins qa/php-corpus/packagist-sample.json --out $C/packagist-top60
```

`qa/php-corpus/packagist-sample.json` pins the top-60 Packagist packages
(popularity ranking of 2026-11-07) to exact versions and dist references;
`--top N --write-pins FILE` re-resolves a ranking. Admission output may live
under `~/.local/share/rustphp-tools/corpora` (survives the `/tmp` wipe) as
well as under the RustPHP temporary root.

Repeat `--manifest` for explicit existing `*-batch-*.jsonl` inventories or for
php-src `membership.jsonl`. Do not supply both complete and batch inventories
of the same corpus unless duplicate processing is intended. Supported schemas:

- Existing inventory: absolute `root`, relative `path`, `size`, `sha256`.
- Magento: relative `output`, `status=retained`, `bytes`, `sha256`.
- php-src: relative `output`, `status=extracted`, `source_bytes`,
  `source_sha256`. `omitted_external_file` / `omitted_no_file_section` rows
  verify retained `original-phpt/<phpt>` bytes/hash and remain explicit omissions.

Packagist retained-files rows are also supported: `kind=php` or `kind=license`,
relative `path`, `size`, `sha256`, with rank/package/member metadata retained.
Licenses are hash-verified and recorded as `license`; they never reach PHP lint
or nikic. By default these paths resolve relative to the manifest parent.
The prepared nested source-batch manifests instead use the common Packagist
root, so set **`--packagist-root` explicitly**; no parent-directory guessing is
performed. Original and retry paths remain relative to that root.

Run each combined batch in a separate fresh admission directory. The current
`combined-summary.json` declares 48 batches / 192,594 PHP files; the complete
retained set exceeds the 100,000-row run budget:

```sh
flock -w 3600 /tmp/rustpy-work/cargo.lock \
  taskset -c 0,1 nice -n 10 python3 scripts/qa/php_corpus_admission.py \
  --php /usr/bin/php --extension mbstring \
  --autoload /tmp/rustpy-work/tmp/phpcorpus/tools/vendor/autoload.php \
  --packagist-root /tmp/rustpy-work/tmp/final-verification-20261030/corpus-prep/packagist \
  --manifest /tmp/rustpy-work/tmp/final-verification-20261030/corpus-prep/packagist/combined-source-batches/batch-0001.jsonl \
  --output /tmp/rustpy-work/tmp/final-verification-20261030/packagist-admission-0001
```

The producer's completed batch inventory is authoritative for which batches to
run. PHP-only batch manifests do not account for licenses themselves; separately
submit explicit license-only manifests with the same source base to retain
license accounting (a license-only run records outcomes but exits nonzero because
it produces no admitted PHP batch). Never combine the complete retained manifest
with its subset batches and claim unique source coverage.

No classification trusts `utf8`, `group`, `negative_looking` or oversize flags.
Exact source bytes and hashes are independently checked. UTF-8, size and syntax
are independent outcomes. Input symlinks and unsafe relative paths are refused.
Oversize/non-UTF8 inputs and omissions are recorded, not silently discarded or
transcoded. The 100,000-row / 1 GiB input budgets fail closed with
`incomplete.txt` rather than silently truncate. Individual hash verification is
bounded at 16 MiB; larger records remain explicit input errors.

The oracle must be **nikic/php-parser v5.9.0**, source reference
`9e33da9553fe7786f0962b35f4e4ecf01be89def`, in both `composer.lock` and
`vendor/composer/installed.json`. Missing/disagreeing metadata fails closed;
metadata is never generated to assert a pin. The runtime probe verifies that
`ParserFactory` is actually loaded from the declared installed package, records
PHP version/binary and nikic's newest supported PHP language version, and checks
`mb_check_encoding`. This trusts the explicitly provisioned installation and
its Composer provenance; it does not independently attest every package byte.
`-n` disables configured ini/auto-prepend scripts; `--extension` accepts module
names only. Omit `--extension mbstring` if built into that PHP executable.

Nikic receives only immutable captured snapshots through the existing
`nikic_dump.php <autoload> <file-list> <out.jsonl>` contract. Small bounded groups
have a 120-second deadline, bounded pipes, and a 64 MiB oracle-output limit.
Each lint has a 10-second deadline. Timeout, output limit and process errors
retire/reap the owned process group and are retained in outcomes. Original
source files are never included/required or rewritten. Snapshots and admitted
copies retain the exact captured bytes, independent of subsequent source edits.

`outcomes.jsonl` preserves each original membership row, actual hash/size,
classification and independent lint result. Raw oracle JSONL and process
records stay in `oracle-*` directories. `summary.json` records identities,
counts and the exact admitted batch roots. Admission is based on nikic
acceptance, **not** PHP lint: PHP 8.4 rejecting nikic-accepted PHP 8.5 source is
not proof of invalid PHP 8.5. It remains admitted with the older runtime's
separate rejection evidence. Oracle rejection is named `oracle_rejected`, not
asserted to be a universal invalid-syntax proof. Lint timeout/error preserves
oracle acceptance but marks the run incomplete. Structural/hash/oracle errors
also mark incomplete; inspect them before any native gate. A successful summary
does not claim omitted, encoded or oversize categories passed the native gate.

Only after admission exits successfully, run **each** listed `batches[].root`
serially and retain every exit status (never merge roots past batch limits):

```sh
flock -w 3600 /tmp/rustpy-work/cargo.lock \
  taskset -c 0,1 nice -n 10 env \
  CARGO_TARGET_DIR=/root/rustphp/target CARGO_BUILD_JOBS=2 \
  RAYON_NUM_THREADS=2 RUST_TEST_THREADS=2 \
  TMPDIR=/tmp/rustpy-work/tmp/final-verification-20261030/native-engine-tmp \
  RUSTPHP_VALID_CORPUS_DIRS=ABSOLUTE_ADMITTED_BATCH_ROOT \
  cargo test --offline --locked --manifest-path qa/Cargo.toml \
  --test parser_sources declared_valid_corpora_are_lossless_and_error_free \
  -- --ignored --exact --test-threads=2
```

Batches are flat, at most 4096 files / 64 MiB and 2 MiB/file. Empty admission
exits nonzero. Rejected or unavailable inputs still require explicit accounting;
this tool does not replace negative recovery, encoding or AST-parity gates.

Fake-tool regression fixtures are in `test_php_corpus_admission.py`; when the
coordinator authorizes execution, run with the same affinity/priority:

```sh
taskset -c 0,1 nice -n 10 python3 -m unittest discover -s scripts/qa -p test_php_corpus_admission.py
```

These fixtures do not invoke PHP, Composer, nikic, Cargo or network tools.

## Admitted corpora (2026-11-07)

Under `~/.local/share/rustphp-tools/corpora/admitted/` (not committed):

- `php-src-8.5.12-r2`: 22,280 PHPT rows; 21,812 admitted in 6 batches, 177
  nikic-rejected, 108 non-UTF-8, 168 `FILE_EXTERNAL` and 14 section-less
  omissions, 1 AST the dumper cannot JSON-encode; PHP 8.4 lint rejects 1,033
  admitted (newer-syntax) sources as an independent cross-check.
- `packagist-top60`: 3,424 PHP files and 60 licenses of the pinned sample, all
  admitted in one batch.

All seven batch roots passed `declared_valid_corpora_are_lossless_and_error_free`
(byte-identical CST, no parse errors).
