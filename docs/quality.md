# Quality gates and deferred verification

This document maps authored checks to their consumers. It is a reproducible final
verification plan, **not a report of new test results**. All new `qa/` harnesses,
fuzz targets and benchmark sources are unexecuted. Existing evidence recorded by
the orchestrator remains valid for its exact revision; it does not cover later source.

| Requirement | Existing or newly authored entry point | Remaining proof |
|---|---|---|
| Unit tests per crate | Workspace `cargo test`; inline `#[test]` and crate `tests/` | Run every crate, report counts/ignored tests; a crate with no executable tests is a coverage gap |
| CPython/parser corpus | `rustphp-syntax/tests/corpus.rs`; CPython oracle and mutation tests | Provision pinned CPython Lib/test and popular-package sources; record accepted/rejected/skipped counts |
| Typeshed/popular valid sources | `qa/tests/parser_sources.rs` includes `.py` and `.pyi`, no silent empty success | Provision pinned valid-source roots; triage every parse/encoding failure |
| Inference conformance subset | `qa/tests/typing_conformance.rs`; extensive `rustphp-semantic/tests/` controls | Execute subset and maintained semantic suite; no full upstream-conformance claim |
| Inspection goldens | Semantic inspection tests, syntax support JSON goldens, TextMate token goldens | Compare diagnostic code/severity/range/quick-fix outputs, review updates |
| Formatter | `rustphp-format/tests/black_corpus.rs`, pinned manifest/provenance and formatter unit fixtures | Run full corpus, idempotency and range/comment/import checks; retain Black-version provenance |
| Refactoring | `rustphp-refactor` fixtures and UI connected editor/refactor tests | Execute stale/read-only/multi-file/undo controls |
| UI snapshots/behavior | Headless egui `rustphp-ui` connected fixtures (`Context::run_ui`), accessibility/tree tests; golden paint digests (`rustphp-ui/src/ui_snapshot.rs`, `app/ui_snapshot_tests.rs`, `qa/goldens/ui/`) | Generate and review the first goldens, then run with `RUSTPHP_REQUIRE_SNAPSHOTS=1`; native scripted screenshots and visual review on each platform |
| Fuzzing | `qa/fuzz/fuzz_targets/python.rs`: lexer/parser/lossless/formatter-idempotency; seed corpus | Provision nightly/cargo-fuzz; bounded serial run, triage/minimize crashes; not exhaustive proof |
| Benchmarks | `qa/benches/editor_pipeline.rs`, Criterion lexer/parser/formatter sizes | Record release hardware/toolchain/baseline/noise; million-line gate separately deferred |
| Platform matrix | Disabled CI Linux/Windows/macOS source recipe; release architecture recipes | Actual native builds and GUI/input/process/keyring/font/browser checks on supported platforms |
| fmt / Clippy | Workspace commands below | Execute on integrated revision, fix concrete findings |
| Dependencies | `qa/deny.toml`: advisories/licenses/source restrictions | Provision cargo-deny and advisory DB, resolve findings, verify vendored/resources/corpus licenses separately |
| Release | [Release checklist](release.md), existing packaging/checksum fixtures | Authorized signed/notarized/native packaging and install/update/uninstall checks; no publication here |

The [per-crate source inventory](quality-inventory.md) identifies declared test sites
and integration files without equating them to executed coverage. Regenerate it after
source integration; its counts refer only to the source used for generation.

## Resource envelope

Use the existing shared `CARGO_TARGET_DIR=/tmp/rustphp-insight3-fix/target` and an
**already allocated** isolated `TMPDIR` inside the existing RustPHP temporary root.
Do not copy caches or make another top-level RustPHP folder. Keep all gates serial.
Linux execution through `scripts/quality.py` selects at most two CPUs from the
current allowed affinity, lowers priority, and exports two Cargo jobs, Rayon workers
and Rust test threads. It refuses execution if the existing target/temp directories
are absent. Its default mode only prints the command.

```sh
export CARGO_TARGET_DIR=/tmp/rustphp-insight3-fix/target
# Set this to the already allocated final-verification directory, not /tmp itself.
export TMPDIR=/path/inside/existing-rustphp-root/final-verification
python3 scripts/quality.py fmt
# Execute only in the authorized final verification stage:
python3 scripts/quality.py fmt --execute
python3 scripts/quality.py clippy --execute
python3 scripts/quality.py unit --execute
python3 scripts/quality.py docs --execute
python3 scripts/quality.py build --execute
python3 scripts/quality.py qa --execute
python3 scripts/quality.py deny --execute
```

Run `python3 -m unittest discover -s qa -p 'test_*.py'` for the authored recipe/generator guards.

The separate `qa/Cargo.toml` and `qa/fuzz/Cargo.toml` have reviewed lockfiles
resolved at final verification (Criterion 0.5.1 and libfuzzer-sys 0.4.13). Shared
dependency versions match the main lockfile; Criterion additionally needs
itertools 0.10.5. Dependency archives, cargo-fuzz/nightly and cargo-deny are not
assumed installed. Run `cargo fmt --manifest-path qa/Cargo.toml -- --check` and the
fuzz manifest equivalent too. fmt/Clippy for QA crates are separate from workspace
checks. The license policy allows listed permissive licenses and MPL-2.0; it is a
technical check configuration, not legal advice or proof that every asset is covered.

The excluded vendored GUI crates also require separate tests. Their lockfiles
were seeded from the workspace lock and resolved centrally (eframe: 428 packages;
egui_glow: 301). Optional upstream features and vendor-only development dependencies
add versions absent from the workspace build. These locks do not prove execution.
Run the following serially under the same resource limits and shared target:

```sh
cargo test --offline --locked --manifest-path vendor/eframe/Cargo.toml --no-default-features --features default_fonts,glow,wayland,x11,persistence,accesskit --lib --config 'patch.crates-io.egui_glow.path="/root/rustphp/vendor/egui_glow"' -- --test-threads=2
cargo test --offline --locked --manifest-path vendor/egui_glow/Cargo.toml --no-default-features --features wayland,x11 --lib -- --test-threads=2
```

The local egui_glow patch is required: standalone vendor commands do not inherit
the parent workspace's patch table. Adjust its absolute path for another checkout.

For valid corpora, set `RUSTPHP_VALID_CORPUS_DIRS` using the platform PATH separator,
including vendored `crates/rustphp-semantic/typeshed/stdlib` and explicitly selected
valid package/test roots, then run `python3 scripts/quality.py corpus --execute`.
The valid-source harness treats non-UTF8 as a reported failure; source-codec and
CPython-oracle gates classify those cases separately. Do not point it blindly at
CPython intentionally invalid fixtures and then suppress errors. For the existing
oracle gates set `RUSTPHP_CORPUS_DIRS` and `RUSTPHP_CORPUS_PYTHON`, and run `python3 scripts/quality.py oracle-valid --execute` and
`python3 scripts/quality.py oracle-mutation --execute` under the same resource envelope.
Its `corpus_perf_100k_lines` and any million-line workload remain performance gates.
Record corpus repository revisions, interpreter version and every exclusion. Empty roots/files, zero parsed sources or zero mutants fail the ignored
acceptance gates; unreadable declared inputs are failures. Non-UTF8 skips remain
explicitly counted and cannot make an otherwise unexercised gate pass.

At the final stage run `python3 scripts/quality.py fuzz --execute` and
`python3 scripts/quality.py bench --execute` separately. Fuzz memory/length/time
limits are explicit. Keep crash artifacts in the allocated temporary root using
libFuzzer's artifact-prefix option; retain minimal regressions before cleanup.
Criterion output shares the existing target and should not be presented as a stable
regression threshold without a measured baseline.

## Native and integration gates

Headless egui is not a native-window test. Linux GUI acceptance uses
`scripts/smoke.sh`: it creates a private Xvfb, launches `./target/debug/rustphp`
(or `./target/release/rustphp` with `RUSTPHP_SMOKE_PROFILE=release`) and forces
`LIBGL_ALWAYS_SOFTWARE=1`. Do not use an external/real `DISPLAY` or bypass the
wrapper with the shared-target binary. Its defaults (debug binary, 120 s timeout,
fixed capture delay) are unchanged; `RUSTPHP_SMOKE_TIMEOUT`, `RUSTPHP_SMOKE_AWAIT_SCRIPT`
and `RUSTPHP_SMOKE_DEADLINE` are opt-in for long scripted measurements.
Set isolated config/temp directories inside the existing RustPHP temporary
root and remove inherited `DISPLAY` and `WAYLAND_DISPLAY` from the child environment;
the wrapper creates its own display. Before capture, the actual fixed-path binary's
SHA must match the centrally verified build/`--binary` identity; the performance
driver additionally checks the traced process executable SHA. A missing fixed-path
binary or SHA mismatch makes this gate unavailable until centrally prepared, not a
reason to change the wrapper or claim another binary was measured.

### Performance driver

`qa/performance/driver.py` (plan by default, `--execute` only at the final stage):

- **Cores and workers.** `--cores` is the CPU-affinity cap of the driver and all
  children (default 10, the shared PC's current cap); `--workers` sets the
  background analysis pool via `RUSTPHP_BACKGROUND_THREADS` (default cores − 1, the
  IDE's own reservation of one core for the UI thread). The roadmap asks for
  "parallel analysis across cores" without naming a core count, so the million-line
  target is measured with the multi-core default; a 2-core run leaves one worker
  and is diagnostic only. Both values are recorded in `run.json`/`acceptance.json`.
- **Million.** The release test binary is built first with
  `cargo test --no-run --message-format=json` outside the 1 GB whole-tree watchdog
  (or supplied as `--test-binary`), then only that binary runs under the watchdog
  and the `--seconds` limit (default 300). `--memory-limit-bytes` adjusts the watchdog.
- **Build profiles.** `--profile debug|release|both` (`--binary` for debug,
  `--release-binary` for release). The roadmap latency/memory targets apply to the
  **release** build, which is what users run; with `both`, the debug result is
  reported alongside and labelled as not carrying the target.
- **Script steps.** The input script records `mark` steps in the trace; the capture
  waits for the whole script up to `--seconds` (60..900) and `--step-scale` stretches
  its waits. A step that never ran is reported as "not reached" and fails, as do the
  checks that depend on it (typing/completion, Power Save, Invalidate Caches).
- **Trace volume.** `--trace-max-rows` (default 1,000,000) caps the trace, and a
  capped trace ends with an explicit `trace_truncated` row that fails acceptance.
  Kinds in `--trace-count-only` (default `frame`) are only counted
  (`suppressed_counts` rows); `index` rows carry the frame total, so background
  indexing stays measurable.
- `cargo bench --locked` for `qa/` needs the refreshed `qa/Cargo.lock` from the
  quality-gates branch; this driver does not use those lockfiles.

A scripted capture can use `--input-script qa/ui-smoke.txt --screenshot <capture.png>`
through that wrapper; the authored script opens Find Action and Settings without
executing project code. Its timing and final capture still need visual review at
the exact scale/theme/font configuration. This path is **software-only**: hardware
GPU/native presentation requests are explicitly unavailable here and require a
separately authorized native-platform path. A requested renderer is not evidence
of the adapter that actually rendered the frames.
`RUSTPHP_SMOKE_UNTRUSTED=1` exercises Safe Mode; default smoke mode explicitly trusts
the fixture project and must never target an arbitrary real checkout.

Windows/macOS require their native runner, input/display system and platform process
cleanup checks. Apply equivalent two-CPU affinity and below-normal priority to the
entire process tree (Windows job/ProcessStartInfo or OS runner policy; macOS runner
CPU allocation). The Linux wrapper deliberately fails closed elsewhere. CI matrix
commands alone do not establish CPU affinity and remain disabled recipes.

Provision and record only the integrations a gate exercises: Python versions,
debugpy/pytest/coverage, notebook kernels, shell/PTY, SSH/Docker/WSL, VCS providers,
database drivers, package managers, browser engine/native-web-preview feature,
keyring and signing tools. Test missing-tool and untrusted-project behavior too.
Network or account tests need isolated credentials/servers and explicit authorization.
Never infer a successful cancellation from a hidden view: verify physical worker
retirement, output drain, child-tree reap and stale callback rejection.

CI has manual dispatch only and an unconditional `if: false` on every job. Release
jobs likewise remain unconditionally disabled; there is no upload/publication job.
Enabling automation is outside this implementation task.
