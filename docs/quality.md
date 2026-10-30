# Quality gates and deferred verification

This document maps authored checks to their consumers. It is a reproducible final
verification plan, **not a report of new test results**. All new `qa/` harnesses,
fuzz targets and benchmark sources are unexecuted. Existing evidence recorded by
the orchestrator remains valid for its exact revision; it does not cover later source.

| Requirement | Existing or newly authored entry point | Remaining proof |
|---|---|---|
| Unit tests per crate | Workspace `cargo test`; inline `#[test]` and crate `tests/` | Run every crate, report counts/ignored tests; a crate with no executable tests is a coverage gap |
| Native PHP parser corpus | `qa/tests/parser_sources.rs`, original PHP fixtures and explicit `.php`/`.phtml`/`.inc` roots | Run bounded UTF-8 batches and report every rejection; no PHP interpreter or upstream-conformance claim |
| Optional Python oracle | `rustphp-syntax/tests/corpus.rs`; explicit `--python` CPython oracle/mutations | Provision pinned Python sources/interpreter separately; record accepted/rejected/skipped counts |
| Optional Python valid sources | `qa/tests/python_parser_sources.rs`, gated by QA `python` feature | Set `RUSTPHP_PYTHON_VALID_CORPUS_DIRS`; triage every parse/encoding failure |
| Native PHP type subset | `qa/tests/typing_conformance.rs`; declared/nullable types, inherited constructor and physical anonymous class | Execute authored subset and maintained native semantic controls; no PHPStan/Psalm/upstream claim |
| Native PHP inspection goldens | `qa/tests/inspection_goldens.rs`, `qa/tests/goldens/` and native analysis fixtures | Compare diagnostic code/severity/range/message and overlay retirement; review updates |
| Native PHP formatter | `qa/tests/formatter_contracts.rs`, PHP formatter unit fixtures and pure-PHP program/comment fingerprint | Run source preservation and idempotence; PHP/HTML uses the native checked-fragment contract. Black fixtures remain optional Python evidence |
| Refactoring | `rustphp-refactor` fixtures and UI connected editor/refactor tests | Execute stale/read-only/multi-file/undo controls |
| UI snapshots/behavior | Headless egui `rustphp-ui` connected fixtures (`Context::run_ui`), accessibility/tree tests; golden paint digests (`rustphp-ui/src/ui_snapshot.rs`, `app/ui_snapshot_tests.rs`, `qa/goldens/ui/`) | Generate and review the first goldens, then run with `RUSTPHP_REQUIRE_SNAPSHOTS=1`; native scripted screenshots and visual review on each platform |
| Fuzzing | `qa/fuzz/fuzz_targets/php.rs`: native lexer/parser/lossless/formatter contracts; original seeds (Python target requires explicit feature) | Provision nightly/cargo-fuzz; bounded serial run, triage/minimize crashes; not exhaustive proof |
| Benchmarks | `qa/benches/editor_pipeline.rs`, Criterion native PHP lexer/parser/formatter sizes; optional Python cases | Record release hardware/toolchain/baseline/noise; million-line gate separately deferred |
| Platform matrix | Disabled CI Linux/Windows/macOS source recipe; release architecture recipes | Actual native builds and GUI/input/process/keyring/font/browser checks on supported platforms |
| fmt / Clippy | Workspace commands below | Execute on integrated revision, fix concrete findings |
| Dependencies | `qa/deny.toml`: advisories/licenses/source restrictions | Provision cargo-deny and advisory DB, resolve findings, verify vendored/resources/corpus licenses separately |
| Release | [Release checklist](release.md), existing packaging/checksum fixtures | Authorized signed/notarized/native packaging and install/update/uninstall checks; no publication here |

The [per-crate source inventory](quality-inventory.md) identifies declared test sites
and integration files without equating them to executed coverage. Regenerate it after
source integration; its counts refer only to the source used for generation.

## Resource envelope

Use the existing shared `CARGO_TARGET_DIR=/root/rustphp/target` and an
**already allocated** isolated `TMPDIR` inside the existing RustPHP temporary root.
Do not copy caches or make another top-level RustPHP folder. Keep all gates serial.
Linux execution through `scripts/quality.py` selects at most two CPUs from the
current allowed affinity, lowers priority, and exports two Cargo jobs, Rayon workers
and Rust test threads. It refuses execution if the existing target/temp directories
are absent. Its default mode only prints the command.

```sh
export CARGO_TARGET_DIR=/root/rustphp/target
# Set this to the already allocated final-verification directory, not /tmp itself.
export TMPDIR=/tmp/rustpy-work/tmp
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

The separate `qa/Cargo.toml` and `qa/fuzz/Cargo.toml` require centrally refreshed
lockfiles after native inspection dependencies change (Criterion 0.5.1 and
libfuzzer-sys 0.4.13). Refreshing a lockfile is not test execution evidence. Shared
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

For native PHP corpora, set `RUSTPHP_VALID_CORPUS_DIRS` using the platform PATH
separator to explicit valid `.php`/`.phtml`/`.inc` source roots, then run
`python3 scripts/quality.py corpus --execute`. Every root must contribute a regular
file. The gate fails on non-UTF-8 input, files over 2 MiB, depth over 32, more than
4096 sources or a batch over 64 MiB; split larger corpora into explicit recorded
batches. Sources and PHP executables are never run. `.phpt` containers, intentionally
invalid source cases and runtime behavior need distinct future/admitted oracles.
Original fixtures are not an upstream PHP/PHPStan/Psalm conformance claim.

Python coverage is opt-in. Use `qa --python`, `corpus --python`, `fuzz --python` or
`bench --python` on the wrapper; the QA Cargo feature is `python`. The inherited
valid parser gate reads `RUSTPHP_PYTHON_VALID_CORPUS_DIRS` (`.py`/`.pyi`). Python-only
oracle stages require `--python`, explicit `RUSTPHP_CORPUS_DIRS` and an available
`RUSTPHP_CORPUS_PYTHON`; they refuse default invocation. For example:

```sh
python3 scripts/quality.py oracle-valid --python --execute
python3 scripts/quality.py oracle-mutation --python --execute
```

Record repository revisions, interpreter versions where applicable, and every
exclusion. Empty/unreadable roots and zero admitted sources fail rather than count
as success. Python oracle results do not establish PHP behavior.

At the final stage run `python3 scripts/quality.py fuzz --execute` and
`python3 scripts/quality.py bench --execute` separately. The default targets native PHP; `--python` explicitly changes the fuzz target.
Fuzz memory/length/time limits are explicit. Keep crash artifacts in the allocated temporary root using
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

- **Cores and workers.** This shared machine permits at most two CPUs, two Cargo
  jobs, two Rayon workers and two Rust test threads at reduced priority. The
  inherited performance driver defaults are not authorization to exceed these
  caps: any separately authorized final run must explicitly pass `--cores 2
  --workers 2`, inherit the capped environment, and record both values. No
  performance workload is run during feature implementation.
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

Provision and record only the integrations a gate exercises: PHP interpreter/debugger
versions for separately authorized runtime acceptance; optional Python versions,
debugpy/pytest/coverage, notebook kernels, shell/PTY, SSH/Docker/WSL, VCS providers,
database drivers, package managers, browser engine/native-web-preview feature,
keyring and signing tools. Test missing-tool and untrusted-project behavior too.
Network or account tests need isolated credentials/servers and explicit authorization.
Never infer a successful cancellation from a hidden view: verify physical worker
retirement, output drain, child-tree reap and stale callback rejection.

CI has manual dispatch only and an unconditional `if: false` on every job. Release
jobs likewise remain unconditionally disabled; there is no upload/publication job.
Enabling automation is outside this implementation task.
