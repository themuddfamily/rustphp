# PHP performance report — 2026-11-07 at e4045dc7

Setup: release builds on WSL2, `nice -n 10`. GUI runs use `scripts/smoke.sh` (private Xvfb,
llvmpipe software rendering) via `driver.py --cores 2 --workers 2`; page cache warm.
Not measured in this section: hardware GPU, Windows, macOS (later sections add them).

## Windows 2026-12-12 (GitHub-hosted windows-2025 runner, software renderer)

Release build on `windows-2025` runners (4 logical CPUs = 2 cores, 16 GB, no GPU), IDE confined to two logical CPUs,
Mesa llvmpipe as OpenGL (the runner has only GDI OpenGL 1.1). Driver: `scripts/qa/windows-perf-a11y/perf_windows.py`
(same workload, script and evaluator as `driver.py`). Details, run ids and findings: `qa/reverify/windows-perf-a11y.md`.

| Check (target) | native10k (two plans, 6 runs) | memory100k (two plans, 4 runs) |
|---|---|---|
| Typing p95 (< 16 ms) | 7.6–10.9 ms in 4 runs ✔, 21.9 ms in one ✘, one run invalid (9 samples) | 23.5–42.7 ms ✘ (median 7 ms; index publication frames) |
| Completion popup p95 (< 100 ms) | 67.6–91.1 ms ✔ | 41.6 / 47.2 ms ✔ (EPYC), 103.1 / 107.5 ms ✘ (Xeon) |
| Cancellation p95 (< 100 ms, extended runs) | 6.2 / 8.3 ms, 34 / 29 samples ✔ | 3.5 / 7.9 ms, 10 / 21 samples ✔ |
| Peak working set (< 1 GB) | 260–266 MB ✔ | 651–655 MB ✔ |
| Cold start (< 2 s) | 236–609 ms ✔ | 305–1,248 ms ✔ |

Functional checks (watcher, Power Save, Invalidate Caches, indexing, virtualization, identity) pass in every run.
A per-frame clone and sort of every changed file (375–425 ms frames with 10,000 untracked files on Windows) was found
and fixed. Not measured: real Windows hardware, hardware GPU, macOS.

Follow-up (branch `fix/win-index-publish-hitch`, run 49007549389): the index was republished ~10 times per `memory100k`
run for the IDE's own settings writes and a re-index of one file took 10–14 s. Watcher paths are now refreshed
directly, unchanged refreshes publish nothing, snapshots share their file entries and the cache is saved by a separate
task: 3 publications per run, one changed file re-indexed in 0.44–0.67 s (100k) / 40–87 ms (10k), `memory100k` popup p95
67–68 ms on an EPYC runner (was 103–108 on the slower Xeon runner, not drawn again), typing p95 8.3 ms in one run and 21.5 ms in the other (was 23.5–42.7), peak working set
528–539 MB. `native10k`: typing 5.6–7.9 ms in two runs, 16.2 ms in the third. The remaining slow typing frames are
spent drawing the editor area and are not diagnosed yet.

## macOS 2026-12-12 (GitHub-hosted macos-15 VM, software GL — indicative)

`scripts/qa/macos-perf-a11y/perf_macos.py` runs the same workload, input script and evaluator on
macOS (run 48986681688, commit d95baf58; Apple M1 (Virtual), 3 vCPU, Apple Software Renderer; three
standard runs per stage). Details and the VoiceOver result: `qa/reverify/macos-perf-a11y.md`.

| Target | native10k | memory100k |
|---|---|---|
| Cold start < 2 s | 316–1,232 ms ✔ | 793–1,072 ms ✔ |
| Typing p95 < 16 ms | 5.8–11.9 ms ✔ | 8.9–12.2 ms ✔ |
| Popup p95 < 100 ms | 73.3 / 80.4 ✔, 104.9 ms ✘ | 79.9 / 95.4 ✔, 102.9 ms ✘ |
| Peak resident memory < 1 GB | 334–379 MB ✔ | 949–982 MB ✔ (1,044–1,054 MB ✘ before ece120531) |
| Cancellation p95 < 100 ms | no sample | no sample |

Popup misses by 3–5 ms in 2 of 6 runs on the software-rendered VM. Cancellation is never exercised:
an analysis takes 21–35 ms and ends before the next request. Fixed here: freed index memory is
returned to the system on macOS (`malloc_zone_pressure_relief`). Not measured: a physical Mac / hardware GPU.

## Quiet-machine recheck 2026-11-29 (GPU vs software, load 2.8–4.7)

Same binary and command as below, two alternating GPU/software runs per stage (standard script).
All GPU runs pass every check; the misses in the busy session were CPU load, not code or GPU.

| Check (target) | native10k GPU | native10k software | memory100k GPU | memory100k software |
|---|---|---|---|---|
| Typing p95 (< 16 ms) | 6.5 / 6.2 ✔ | 6.7 / 8.1 ✔ | 10.3 / 8.0 ✔ | 8.8 / 9.7 ✔ |
| Completion popup p95 (< 100 ms) | 36.5 / 36.9 ✔ | 52.8 / 56.2 ✔ | 51.4 / 57.9 ✔ | 70.0 / 68.6 ✔ |
| Peak app memory (< 1 GB) | 420 / 417 MB ✔ | 358 / 348 MB ✔ | 832 / 873 MB ✔ | 770 / 832 MB ✔ |
| Cold start (< 2 s) | 463 / 487 ms ✔ | 268 / 295 ms ✔ | 625 / 596 ms ✔ | 456 / 492 ms ✔ |

The GPU popup is ~30% faster than llvmpipe. One software native10k run had no cancellation
sample (the standard script's known lack of evidence; see the extended runs below).

## Hardware GPU 2026-11-29 at main 84b45305

GPU: NVIDIA GeForce RTX 5070 Ti through WSL2 `/dev/dxg`. The IDE reports the adapter as
`D3D12 (NVIDIA GeForce RTX 5070 Ti)`, OpenGL 4.6 core, Mesa 25.2.8 d3d12 Gallium driver.
Command: `driver.py --profile release --renderer gpu --cores 2 --workers 2` under
`nice -n 10 taskset -c 10,11` (new `RUSTPHP_SMOKE_RENDERER=gpu` in `scripts/smoke.sh`).
This is the same private Xvfb, with `LIBGL_ALWAYS_SOFTWARE` unset and `GALLIUM_DRIVER=d3d12`.
Frames are drawn on the GPU and copied into Xvfb (Mesa software-winsys present). There is no DRI3
there and no window on the desktop. The result JSON records `adapter` and the
`actual_renderer` check rejects software rasterizers. A private headless weston was unnecessary.

The machine was busy with other agents (load average 12–21; the 11-26 quiet runs were at 3–5).
That's why software runs of the same binary were interleaved as a same-conditions control.
Values are run 1 / 2 / 3, and [pair] is one later GPU/software pair at load 6–12.

| Check (target) | native10k GPU | native10k software, same session | memory100k GPU | memory100k software, same session |
|---|---|---|---|---|
| Typing p95 (< 16 ms, 57 samples) | 18.4 / 20.9 / 24.1 [18.9] ✘ | 15.1 / 19.2 / 16.2 [15.9] | 18.7 / 18.5 / 20.1 [10.0 ✔] | 22.8 / 19.5 / 10.2 [9.7] |
| Completion popup p95 (< 100 ms) | 100.2 / 119.4 / 115.6 [99.2] | 121.6 / 117.9 / 125.1 [100.9] | 98.0 / 59.2 / 96.8 [55.8] ✔ | 130.5 / 110.4 / 74.5 [77.8] |
| Cancellation p95 (`--cancellation-edits 300`) | **28.3 ms, 149 samples** ✔ | — (11-26: 15.4 ms, 19) | **23.4 ms, 140 samples** ✔ | — (11-26: 16.4 ms, 21) |
| Peak app memory (< 1 GB) | 425–439 MB ✔ | 351–369 MB | 847–908 MB ✔ | 792–826 MB |
| Cold start (< 2 s) | 915–1,308 ms ✔ | 331–513 ms | 558–844 ms ✔ (1,332 ms in the extended run) | 441–937 ms |

Watcher, Power Save, Invalidate Caches, background indexing, virtualization and process identity
passed in every run. The GPU run of the last pair passed all memory100k checks.

Findings:
- Typing and popup latency do not get better on the GPU. Both are UI-thread layout time and
  the latency depends on CPU contention on the two capped cores. Under the same load,
  software and GPU runs mostly miss the same targets. native10k typing p95 is ~3–5 ms higher
  on the GPU, probably because the d3d12 driver and the GPU→CPU frame copy share those two cores.
- The GPU path costs ~70 MB more resident memory (D3D12/dxcore driver) and 0.4–0.9 s more cold start
  (device creation). Both stay within target.
- Extended GPU runs produce ~7× more superseded-analysis cancellations (140–149 vs ~20), all
  under 30 ms p95.
- Software runs in this busy session miss targets that the quiet 11-26 runs met (popup 54–85 ms).
  A quiet-machine recheck should confirm the regression comes from load and not from code.

## Recheck 2026-11-26 at main e7ce87b7 (after footprint profiles, LSP overlay fix, a11y text runs)

Release `cargo build --release -p rustphp` (PHP-only, 363 MB). `driver.py --profile release --renderer
software --cores 2 --workers 2` under `taskset -c 10,11`, private Xvfb via `scripts/smoke.sh` (the IDE
has no `WAYLAND_DISPLAY`, `DISPLAY` is the Xvfb). Three standard runs per stage (the unchanged script, 90/110 s).
The first ran at load average ~10–18 from other agents' builds, the other two at load ~3–5.
Cancellation comes from separate extended runs (`--cancellation-edits 300`).

| Check (target) | native10k now | native10k 2026-11-10 | memory100k now | memory100k 2026-11-10 |
|---|---|---|---|---|
| Typing p95 (< 16 ms, 57 samples/run) | 5.2 / 7.5 / 8.8 ms ✔ | 7.1 ms | 8.5 / 12.1 / 13.4 ms ✔ | 8.5–13.3 ms |
| Completion popup p95 (< 100 ms, 137 samples/run) | 54.0 / 56.1 / 85.3 ms ✔ | 55.7 ms | 62.2 / 65.5 / 71.2 ms ✔ | 65.9–71.7 ms |
| Cancellation p95 (< 100 ms) | **15.4 ms, 19 samples** ✔ | 3.8 ms, 1–2 samples | **16.4 ms, 21 samples** ✔ | 4.2–10.1 ms, 1–2 samples |
| Peak app memory (< 1 GB) | 350–361 MB ✔ | 344 MB | 793–814 MB ✔ | 739–752 MB |
| Cold start (< 2 s) | 250 / 294 / 444 ms ✔ | 254 ms | 401 / 559 / 575 ms ✔ | 394–418 ms |

The loaded first run gave the slowest native10k values and the slowest memory100k popup and
cold start. memory100k typing varied 8.5–13.4 ms on the quiet machine too, the same spread as
2026-11-10. Overall typing, popup and cold start match 2026-11-10. memory100k peak memory is ~50 MB (7%) higher than on
2026-11-10, still 19% under the limit.

Cancellation: with the standard script's 30 edits only 0–4 edits land while the previous
background analysis is still running. Two of the six standard runs therefore report no sample
and fail that check for lack of evidence, not latency. `--cancellation-edits 300` (finer
interval sweep, new in `driver.py`) yields 19 (native10k) and 21 (memory100k) actual
superseded-worker cancellations per run; all other checks pass in those runs too. Its extra
typing also triggers automatic completion popups, so typing/popup statistics are taken from
the standard runs only (extended runs: popup p95 9.4–10.4 ms over ~676 mostly-auto samples,
not comparable). Use the extended run for cancellation evidence.

Not run: the million-line gate and largefile (unchanged code paths). Not measured: hardware
GPU, Windows, macOS.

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
- Hardware GPU: add `--renderer gpu` (private Xvfb, Mesa d3d12 on WSL2; the run fails if the IDE reports a software rasterizer)
- `qa/performance/ide_memory.py --project <laravel-app|magento2> --open-file <file>`
- `cargo run --release -p rustphp-analysis --features dev-examples --example php_laravel_latency -- --root <laravel-app> [--file active.php]`
