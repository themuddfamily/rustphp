# PHP performance report — 2026-11-07 at e4045dc7

Setup: release builds on WSL2, `nice -n 10`. GUI runs use `scripts/smoke.sh` (private Xvfb,
llvmpipe software rendering) via `driver.py --cores 2 --workers 2`; page cache warm.
Not measured: hardware GPU, Windows, macOS.

## Indexing (roadmap: Performance)

| Project | Engine cold / warm | IDE (2 cores) cold / warm | Peak memory |
|---|---|---|---|
| Laravel app + vendor (9,649 files) — target < 60 s / < 3 s | 1.7 s / 0.35 s (24 threads); 2.1 s / 0.32 s (2 threads) | 3.9 s / 0.37–0.56 s | 447 MB (388 MB settled) |
| Magento 2.4.8 + vendor (41,519 files) — "usable" | 6.5 s / 1.1 s | 22.1 s / 0.7–1.2 s, UI kept painting | 1.13 GB |

PhpDb parse, text, model, augmented-class and memo caches use least-recently-used,
weight-bounded eviction (`rustphp-semantic` `php/lru.rs`); parses are bounded by source size.

## Million-line gate (roadmap: PHP quality corpus)

`driver.py million`, 2 cores, 1 GB watchdog: **pass**. 1,255,936 lines in 512 files, 173,056
symbols. Parse 1.0 s; index 1.0 s cold / 0.09 s warm; 2-worker inspection 25.6 s, serial
re-inspection 45.5 s with identical results; peak 762 MB.

## IDE targets (roadmap: Performance targets)

| Check | native10k | memory100k | largefile |
|---|---|---|---|
| Cold start (< 2 s) | 485 ms ✔ | 449 ms ✔ | 692 ms ✔ |
| Peak app memory (< 1 GB) | 462 MB ✔ | 915 MB ✔ | — |
| Background indexing / Power Save / Invalidate Caches | ✔ | ✔ | — |
| File watcher (< 2 s) | 207 ms ✔ | 97 ms ✔ | — |
| Large-file mode | — | — | ✔ |
| Typing p95, 5,000-line script (< 16 ms) | 7.1 ms ✔ | 8.5–13.3 ms ✔ | — |
| Completion popup p95 (< 100 ms) | 55.7 ms ✔ | 65.9–71.7 ms ✔ | — |
| Cancellation p95 (< 100 ms) | 3.8 ms ✔ (1 sample) | 4.2–10.1 ms ✔ (1–2 samples) | — |

Laravel completion (engine, `php_laravel_latency`): p95 10–25 ms for `$this->`, `$request->`,
`User::`, `User::where()->`, `$user->`, `Route::`, `DB::table()->`, `collect()->`,
`response()->`; first request on a fresh database 57–81 ms.

Typing, popup and cancellation rows re-measured 2026-11-10 at 35e14333 (release, 2 cores,
Xvfb llvmpipe; memory100k over 3 runs). Same runs: peak app memory 344 MB / 739–752 MB, cold start
254 ms / 394–418 ms (1,976 ms on the first launch after a rebuild).

Open: cancellation evidence is thin (1–2 samples per stage, most analyses finish before the next
edit); hardware GPU, Windows and macOS are not measured.

## Fixes found by this stage

- Every completion and inlay-hint request re-inferred all 5,000 top-level statements: the walk
  now resumes from a checkpoint before the edited statement. Reindexing re-parsed open buffers
  and freed the old index on the UI thread; completion collected all ~234k project symbols.
- Per-keystroke injection discovery, gutter markers and (≥48 KB) highlighting ran on the UI
  thread; completion repainted every 4 ms while computing; cancels were logged for finished jobs.

- Inference kept a full copy of the variable set per statement (6.8 GB on the 5,000-line
  script): now journaled snapshots over a shared base.
- Size-blind parse cache (1.24 GB on the million-line run): now bounded by source size.
- `int * 2` inferred `int|float`, producing 24,576 false Incompatible return type problems.
- Quadratic completion duplicate checks: now hashed.
- Failed language-server autostart retried every 2 s: now every 30 s with unchanged settings.

## Reproduce

- `qa/performance/driver.py million --test-binary <php_million_line_project> --cores 2 --workers 2 --execute`
- `qa/performance/driver.py native10k|memory100k|largefile --profile release --release-binary target/release/rustphp --cores 2 --execute`
- `qa/performance/ide_memory.py --project <laravel-app|magento2> --open-file <file>`
- `cargo run --release -p rustphp-analysis --features dev-examples --example php_laravel_latency -- --root <laravel-app> [--file active.php]`
