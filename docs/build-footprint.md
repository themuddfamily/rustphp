# Build footprint

How big `target/` gets, why, and the settings and commands that keep it small.
Measurements: 2026-11-26, rustc 1.99.1, rust-lld, x86_64 Linux.
`scripts/dev/target-footprint.sh [TARGET_DIR]` reports the current breakdown
(by category, crate and feature configuration).

## Result (clean target, main 0552b68f + footprint/final, 2026-11-26)

Measured from an empty `target/` with `scripts/dev/target-footprint.sh` after each stage
(`VERIFY_CORES=24`):

| Stage (cumulative) | Target | Test executables | rlib + rmeta | Result |
|---|---|---|---|---|
| `scripts/dev/verify.sh php`: fmt, strict clippy `--all-targets`, `cargo test --workspace` | **5.9 GB** | 1.7 GB | 3.2 GB | 7067 passed, 0 failed, 146 ignored (122 test targets incl. doctests) |
| + `scripts/dev/verify.sh python`: strict clippy with every crate's `python`, lib tests of the python crates | **7.7 GB** | 2.2 GB | 4.2 GB | 3922 passed, 0 failed, 18 ignored (21 lib test binaries) |
| + `cargo build -p rustphp` (PHP-only binary, 237 MB) | **9.3 GB** | 2.2 GB | — | builds |

The 78 GB baseline (binary + PHP-only and python workspace tests + clippy, 2026-11-26
morning) corresponds to the 9.3 GB row: **−88%**. `verify.sh python --full` (also the
python crates' integration tests and the UI/CLI/LSP/binary python tests) would add
roughly one more copy of those crates' test executables and the UI stack's python
rlibs: an estimated +3 GB (not measured).

Contributions: one integration test binary per crate (the largest: semantic 189 → 1,
analysis+syntax 82 → 3, 24 crates 125 → 27, the `rustphp` binary 2 → 1); PHP-only
default features; split, zlib-compressed DWARF; heavy examples behind
`dev-examples`; database drivers linked only by the binary; the compressed typeshed blob.

## Where the space goes

Before the changes (2026-11-26 morning): a shared debug target after PHP-only and
python workspace tests, clippy and the binary (91 GB):

| Category | Size |
|---|---|
| test executables | 68.3 GB |
| rlib / rmeta | 7.4 / 2.1 GB |
| example executables | 5.7 GB |
| build scripts, fingerprints, dep-info | 0.4 GB |

By feature configuration, the executables were 19.2 GB PHP-only and 52.6 GB python.
Many crates used to enable `python` by default, so a plain `cargo test --workspace`
built the python configuration. Since 2026-11-26 no crate enables `python` by
default: `cargo test --workspace` is the PHP-only product configuration and the
python configuration is opt-in (`scripts/dev/verify.sh python`, or
`--features <crate>/python`; for the binary `--features rustphp/python`).

One test executable (the `rustphp-ui` lib tests, 665 MB on disk):

| Section | Size |
|---|---|
| `.text` | 145 MB |
| `.rodata` | 46 MB |
| `.debug_*` (line tables of workspace crates, plus std) | 325 MB |
| `.symtab` / `.strtab` | ~100 MB |
| `.eh_frame`, `.gcc_except_table`, relocations | ~45 MB |

Dependencies are built with `debug = false`; the DWARF comes from the workspace
crates (`debug = "line-tables-only"`), and every test executable carries its own
copy of the line tables of everything it links.

## Biggest lever: one test executable per crate

Each integration test file is its own executable linking the whole crate graph.
Consolidating rustphp-semantic's tests into one binary took 189 executables
(~20 GB) to 1 (0.16 GB) with identical test counts. Merging the other crates' tests
the same way removes most of the 68 GB. The settings below then shrink each
remaining executable.

## Profile settings (applied)

| Setting | UI test binary | Backtraces | Cost |
|---|---|---|---|
| before | 665 MB | file:line | — |
| `split-debuginfo = "unpacked"` (`[profile.dev]`) | 400 MB (−40%), plus 167 MB of `.dwo` files | file:line (std, `addr2line`, `llvm-symbolizer`, gdb read the `.dwo` beside the objects) | none measured; `.dwo` of library crates are shared by every binary that links them |
| + `-Wl,--compress-debug-sections=zlib` (`.cargo/config.toml`, Linux) | 308 MB (−54% in total; measured on the real link) | file:line (std panic backtraces, `llvm-symbolizer`) | zlib at link time (lld compresses in parallel); no measurable change in test start-up |
| zstd instead of zlib | 298 MB | **no file:line**: std's symbolizer cannot read zstd sections | rejected |
| strip debuginfo | 334 MB | function names only | rejected (no file:line) |

The `.dwo` files live in `target/*/deps` next to the objects. Moving a test
binary elsewhere keeps working while the target directory exists. Release
builds keep `debug = 1` without split DWARF, so packaged binaries are self-contained.

Not changed: `opt-level` of the UI crate in tests stays 0. Its `.text` (125–145 MB)
would shrink at opt-level 1, but that adds compile time to every UI edit, which is
the most frequent build. `codegen-units` stays at the default: fewer units save
little space (the DWARF is per crate, not per unit) and serialise compilation.

## Examples

`cargo test` builds every example to check that it compiles. `test = false` does
not prevent that; unmet `required-features` does. The corpus, acceptance and
diagnostic examples (3.3 GB of executables per configuration) need
`--features dev-examples`:

| Crate | Examples |
|---|---|
| rustphp-ui | windows_platform_acceptance, windows_browser_acceptance, windows_chromium_diagnostic |
| rustphp-project | windows_acceptance, windows_interpreter_acceptance, windows_php_acceptance |
| rustphp-analysis | php_corpus, php_laravel_latency, corpus_probe (also `python`) |
| rustphp-format | black_corpus, black_diff, format_file, php_format_files |
| rustphp-semantic | php_completion_corpus, php_script_completion, php_semantic_corpus |

```sh
cargo run --release -p rustphp-analysis --features dev-examples --example php_corpus -- ...
```

The packaging scripts under `qa/windows` and `scripts/qa/windows-acceptance` pass
the feature. Small examples (rustphp-syntax's `php_golden` and parsers, i18n,
index) are unchanged; `php_golden`'s tests still run in CI.

## Feature configurations

24 of the 41 crates contain `python`-gated code (`python` feature): the language
crates (syntax, semantic, analysis, index, format, refactor, search, project),
run/test/debug, tools (packages, lsp, highlight, templates, spell, grammar,
gherkin, regex, deploy, console) and the UI, CLI and binary. Enabling `python`
changes those and everything depending on them. Only the leaf crates (core,
text, settings, vcs, terminal, db, http, docker, …) are shared. A python test run
is therefore a second copy of almost every test executable.

`scripts/dev/verify.sh` runs:

| Mode | Commands |
|---|---|
| `php` (default; the product) | `cargo fmt --check`; strict clippy `--workspace --all-targets`; `cargo test --workspace` (default features are PHP-only) |
| `python` | strict clippy `--workspace --all-targets --features <every crate>/python`, which type-checks all tests and examples without linking executables, plus the `cpython_oracle` example on its own (`--features rustphp-syntax/cpython-oracle`); then `cargo test --workspace --lib` with the same features |
| `python --full` | `cargo test --workspace` with the python features: also every integration test, i.e. the full second copy, for release verification only |
| `all` | `php` then `python` |

Resources follow AGENTS.md: `VERIFY_CORES` (default 2) caps Cargo jobs, Rayon
workers and test threads, with CPU affinity and nice 10.

## Worktrees and a shared target directory

Measured with two worktrees of the same commit building `rustphp-text` into one target
directory:

- **No duplication:** both produce the same artifact names
  (`librustphp_text-6a914f0ac12bc93a.rlib`, `rustphp_text-b862b621dcd4a3e0`). Cargo
  derives a path crate's metadata hash from its path relative to the workspace, so
  worktrees overwrite each other instead of keeping copies. Duplicates in a shared
  target come from feature configurations, profiles and flags, not from worktree paths.
- **Wrong results:** after worktree B changed `rustphp-text` and rebuilt, worktree A
  (unchanged sources) reported every unit `Fresh`. It reused the library compiled from
  B's sources (its `.rmeta` names `/…/fp-b/crates/rustphp-text/src/lib.rs`). Tests in A
  then run B's code. The same effect once hid a vendored-crate patch from a worktree
  build (the `+rustphp` version suffix on the vendored AccessKit crates works around it).

Options considered:

| Option | Correct | Disk | Notes |
|---|---|---|---|
| shared target, build in each worktree (old setup) | **no** | 1× | silent cross-worktree reuse, rebuild thrash |
| a target dir per worktree | yes | N× the executables | each worktree compiles everything once; executables dominate the size |
| per-worktree target + sccache | yes | N× executables, deps cached | sccache keys on absolute paths/args; workspace crates need `--remap-path-prefix`; executables are still per target |
| **one build checkout** (`scripts/dev/wt-cargo.sh`) | yes | 1× | worktrees edit; builds run serially in one fixed checkout, which they mirror into |

Use `scripts/dev/wt-cargo.sh <cargo args>` from any worktree. It takes a lock and
mirrors the worktree into `$RUSTPHP_BUILD_DIR` (default `/tmp/rustpy-work/build`)
with `rsync --checksum`, without preserving mtimes, so only changed files look new
to cargo. Then it runs cargo there against the shared target. Builds were already
serialised by cargo's target lock, so nothing is lost in parallelism. Paths in
panics and debuginfo then point into the build checkout (same relative layout).

The build checkout must use its **own** target dir, not the main checkout's: the
agent wrapper (`scripts/dev/agent-cargo.sh`) sets `CARGO_TARGET_DIR` to
`$RUSTPHP_BUILD_DIR-target` (default `/root/.cache/rustphp-build-target`). On
2026-11-27 a verification in the main checkout reused `rustphp-core` test binaries
compiled earlier in a since-deleted worktree against the shared target: they still
read packaging files through that worktree's baked-in `CARGO_MANIFEST_DIR` and 8
identity tests failed with "No such file". Two target dirs (main checkout, build
checkout) cost one extra copy of the executables, about 10 GB at today's footprint.

## Dynamic linking for tests (evaluated, not adopted)

Prototype (commit f7346d0e, reverted): a `rustphp-dylib` crate (`crate-type = ["dylib"]`,
the bevy `dynamic_linking` pattern) re-exporting the UI's heaviest third-party crates
(eframe/egui, image, resvg, ureq, regex, serde_json, notify, ignore, chrono, toml,
similar, crossbeam, parking_lot, pulldown-cmark), linked by rustphp-ui under a
`dynamic-linking` dev feature. std then links dynamically as well.

| Build (rustphp-ui lib tests, current profile) | Size |
|---|---|
| static | 308 MB |
| dynamic-linking | 276 MB (−32 MB, −10%), plus `librustphp_dylib.so` 75 MB built once |

Why so little: of the ~162 MB of sized code in a UI test binary, ~50 MB is workspace
code and ~45 MB is `core`/`alloc`/`std`, mostly generic instantiations for workspace
types. Those stay in every binary whatever is shared. Only part of the ~67 MB of
third-party code moves into the library.

Costs:
- Every direct run needs `LD_LIBRARY_PATH` with `target/debug/deps` and the toolchain's
  `lib/rustlib/<triple>/lib` (for `libstd-*.so`). `cargo test`/`run` set it; scripts and
  the Xvfb smoke runs that start binaries directly do not.
- Tests that re-execute their own binary with a cleared environment break
  (`plugin_host::tests::plugin_tools_get_their_exact_paths`: "librustphp_dylib.so: cannot
  open shared object file"). 2232 of 2233 UI tests passed.
- Feature unification must keep the dylib's dependency features identical to the
  UI's, or rustc refuses to link two copies.

With one test executable per crate, only a few executables link the UI (its lib
tests, its integration tests, the binary, the CLI). The saving (~30 MB each) about
equals the shared library's 75 MB. `-C prefer-dynamic` for std alone saves less still
(std's own code is a few MB; its generics are instantiated per binary).
Recommendation: keep static linking; test consolidation and the split, compressed
DWARF are the effective levers.

## Round 2: dependency graph (2026-11-29)

Measured in a private, initially empty target (`-j 6`, 12 cores, nice 10, on a
shared machine with load 40–60, so times are indicative), main f426d549 vs
fix/footprint-deps:

| Stage (cumulative) | main: size / time | branch: size / time |
|---|---|---|
| `cargo clippy --workspace --all-targets` | 0.86 GB / 786 s | 0.86 GB / 428 s |
| + `cargo test --workspace --no-run` | 5.61 GB / 1740 s | 5.52 GB / 1161 s |
| + `cargo build -p rustphp` | **7.23 GB** / 845 s | **6.75 GB** / 374 s |
| + python clippy and python `test --lib --no-run` (verify.sh python's feature set) | **8.79 GB** / ≈1150 s | **8.37 GB** / 714 s |

Cargo.lock: 871 → 856 packages; names with several versions 70 → 68 (all targets),
55 → 53 on Linux.

**Feature drift recompiled the dependency graph.** A dependency whose features
differ between two builds is compiled twice, and so is every crate above it.
`serde_json` had three feature sets: `cargo build -p rustphp` (no
`float_roundtrip`: only the python-only notebook enabled it), the workspace build
(`float_roundtrip`) and every test/`--all-targets` build (`arbitrary_precision`,
`unbounded_depth` from a rustphp-syntax dev-dependency). Everything above serde_json
(mongodb, bson, lsp-types, jsonschema, ureq users, all workspace crates) had a copy
per set, so building the binary after the tests recompiled ~580 crates. Now:

- `serde_json` is declared once with `preserve_order`, `float_roundtrip`,
  `unbounded_depth` (workspace dependency). Tests also run the serde_json the product
  ships (before, all tests ran with `arbitrary_precision`, the product without).
- `arbitrary_precision` only for the `cpython_oracle` example, behind
  `rustphp-syntax`'s `cpython-oracle` feature
  (`cargo test -p rustphp-syntax --features cpython-oracle --example cpython_oracle`).
- `url` with `serde` everywhere (pep508_rs enabled it in python builds only).

Check for drift with
`diff <(cargo tree -p rustphp -e normal,build --prefix none -f '{p} [{f}]' | sort -u) <(cargo tree --workspace -e normal,build,dev --prefix none -f '{p} [{f}]' | sort -u)`
(third-party lines should differ only by dev-only crates). The remaining
binary-vs-tests recompilation is of workspace crates: `--workspace` enables
`python` through rustphp-notebook's default feature (feature configurations,
see footprint-variants).

Other changes: unused dependencies removed (cargo-machete: `ureq` in rustphp-debug,
`log` in rustphp-http and rustphp-updates, `serde_json` in rustphp-net; `tokio` in
rustphp-db is kept, it turns on the runtime mongodb's sync API needs); `dirs` 6 → 7
(wry uses 7; only `preference_dir` changed, unused); `windows-sys` 0.59 → 0.61 in
rustphp-format; `cargo update -p env_logger -p jiff -p notify -p arboard -p
anstyle-query -p anstyle-wincon -p socket2 -p uds_windows` (drops the windows-sys
0.59/0.60 families and defmt).

Remaining duplicates, fixable only upstream or with a larger migration:

| Duplicate | Pulled by |
|---|---|
| digest 0.10/0.11 (sha1, sha2, hmac, md-5) | mongodb 3.9 uses 0.11; wry, tungstenite 0.26, ed25519-dalek, ours use 0.10 — moving ours would not remove 0.10 |
| rand 0.9/0.10, getrandom 0.2/0.3/0.4 | bson/mongodb/tungstenite vs boa; ring, tempfile, uuid |
| thiserror 1, syn 1, toml 0.8/toml_edit/winnow 0.5, heck, proc-macro-crate | gtk-rs 0.18 stack (webkit2gtk for wry on Linux), winit 0.30 (sctk 0.19, calloop 0.13, rustix 0.38), pep508_rs =0.9.2 (python), jni 0.21 |
| hashbrown 0.14/0.16/0.17, rustc-hash 1 | rowan 0.16, dashmap (boa), accesskit |
| roxmltree 0.20/0.21 | fontconfig-parser (resvg) needs 0.20; ours pinned to =0.20.0 (0.21 changes `attribute()` name matching) |
| phf 0.13/0.14, num-bigint 0.4/0.5, itertools | cssparser/selectors vs boa; num vs boa; pep508_rs |
| webpki-roots 0.26 | ureq 2 (0.26 is a shim over 1.x; ureq 3 is an API migration across 8 crates) |
| nix 0.28, miniz_oxide 0.8, openssl-probe 0.1, base64 0.23, smol_str 0.2 | portable-pty, png, git2, usvg, winit |

Heavy dependencies were already trimmed in round 1 (default features off for
mongodb, boa, ureq, tokio, image, resvg, jsonschema; drivers, Boa and D-Bus in
binary-only crates). git2 keeps `ssh` and `https` (built-in SSH transport; OpenSSL
on Linux comes from libgit2/libssh2 only). Not changed: `serde-saphyr` (OpenAPI YAML
in rustphp-http) next to `yaml-rust2` — a small crate, and replacing it changes the
YAML dialect accepted.

## Round 2: profiles, symbols and embedded assets (2026-11-29)

Measured in a private target with the standard developer loop (`cargo clippy --workspace
--all-targets`, `cargo test --workspace --no-run`, `cargo build -p rustphp`, then
`verify.sh python`'s clippy and `--lib` test builds), `-j 6` on 12 cores:

| Loop (cumulative) | Before (main f426d549) | After | Test executables | Binaries + proc-macros |
|---|---|---|---|---|
| PHP-only (clippy + tests + binary) | 7.3 GB | 7.1 GB (−3%) | — | — |
| + python (clippy + `--lib` tests) | 9.2 GB | 8.9 GB (−3%) | 2.40 → 2.20 GB (−8%) | 0.41 → 0.37 GB |

Compile times were 55 min before and 22 min after for the PHP loop, but only because
the machine's load from other builds fell from ~70 to ~30 in between; neither change
affects compilation (a linker flag and two statics). Test run time is unchanged within
that noise: rustphp-ui lib tests (2237 passed, 51 ignored) 31.8 s before, 23.9 s after;
rustphp-semantic lib tests (640 passed) 9.4 s before, 6.0–7.0 s after (8 test threads).
rlibs, rmeta and split DWARF (6.1 GB of the 8.9) are unchanged: see below for why they
are large and what would shrink them.

Where a test executable's bytes went before (rustphp-ui lib tests, 286 MB):
`.text` 114 MB, `.strtab` 73 MB (symbol names), `.rodata` 26 MB, DWARF left in the
binary 31 MB (zlib), `.eh_frame` 12 MB, `.symtab` 12 MB, `.gcc_except_table` 8 MB.

Applied:

| Change | Effect |
|---|---|
| `-Wl,--discard-all` for Linux links (`.cargo/config.toml`) | about −10% per executable; in the loop above, both changes together: rustphp-ui lib tests 286.5 → 252.7 MB, `rustphp` binary ~240 → 217 MB |
| embed each bundled font and inspected source once (`theme::BUNDLED_MONO_FACES` was a `const`, so its `include_bytes!` data was copied at each use; svg preview, notebook and tests embedded the fonts again) | −4.4 MB on the UI lib test binary (252.4 → 247.9 MB), −2 to −3 MB per other binary linking the UI |

`--discard-all` removes symbols that are local in the input objects (private and
internal functions). Panic backtraces keep names and file:line for workspace code
(from the split DWARF), std, and release builds (`debug = 1` for every crate);
private functions of dependencies, which dev builds compile without debuginfo, show
as `<unknown>` (checked with a two-crate test: `b::private_helper` → `<unknown>`,
everything else unchanged). Hidden symbols that the linker turns into locals (most
generic instantiations, 178k of the UI binary's 225k symbols, 48 MB of names) are
not affected; only a full `strip` removes them, and that also drops the DWARF
(no file:line), so it stays rejected.

Evaluated, not applied:

| Option | Result |
|---|---|
| `debug = "line-tables-only"` for dependencies (`[profile.dev.package."*"]`) | `cargo test -p rustphp-ui --lib --no-run` target 2.7 → 3.7 GB (+37%: build scripts and proc-macros get DWARF too, rlibs +0.4 GB); UI test binary 252 → 273 MB. Would only restore names of private dependency functions. |
| zlib-compressed debug sections | still pay off: the UI test binary is 375 MB with them decompressed, 286 MB compressed (−89 MB) |
| `-Wl,--icf=safe` | −5 MB (−1.7%) on the UI test binary; not worth the longer link |
| `[profile.dev.build-override]` (strip/debug for build scripts and proc-macros) | proc-macros and build scripts already have no DWARF (`package."*"` applies to them); a separate host profile would compile crates used both at build time and at run time (serde, memchr, …) twice |
| `codegen-units` | duplicate local instantiations across the 16 CGUs are only 2.7 MB of the UI binary's 114 MB `.text`; fewer units would serialise compilation |
| v0 vs legacy mangling | v0 is the default; `legacy` needs `-Z unstable-options` |
| `split-debuginfo` | rustc puts a copy of each `.dwo` inside the rlib as well as beside it (0.37 GB of rlib in the loop above); no stable flag avoids it (`packed` makes a `.dwp` per executable instead) |

Why the workspace rlibs are big: an rlib is mostly object-file overhead, not code.
`librustphp_settings` (70 MB) has 7.7 MB of machine code; the rest is symbol and
section names (`-ffunction-sections` puts every function name in the string table
twice), relocations for the debug sections, the line tables, the `.dwo` copy and
12 MB of metadata. `librustphp_ui` (374 MB at the test profile's opt-level 0) has
42 MB of code, 82 MB of string table, 33 MB of debug relocations, 23 MB of code
relocations, 20 MB of line tables and 36 MB of `.dwo`. Generic code is spread out:
the largest groups in the UI test binary are drop glue (5.4 MB), serde_json
deserialisation of derived types (~5.5 MB across `deserialize_struct`, `visit_map`,
`visit_seq`), egui popups/menus (1.7 MB) and slice sorting (2.5 MB); no single
monomorphisation hot spot is worth a `dyn` rewrite. Embedded assets are small
(11 MB of fonts and fixtures in the UI, 1.8 MB spell words, 1.6 MB PHP stubs).

Copies, not single artifacts, dominate the shared targets: `cargo build -p rustphp`
after `cargo test --workspace` rebuilds most workspace crates because the binary's
feature set differs from the workspace's (see the variants work).

### Build checkout target and cargo-xwin cache

`/root/.cache/rustphp-build-target` (14.6 GB on 2026-11-29): rlib 6.2 GB, rmeta 2.9 GB,
test executables 2.7 GB, `.o`/`.dwo` 1.5 GB, build scripts 0.5 GB, proc-macros 0.4 GB.
It holds 9 builds of `librustphp_semantic` and 12 of `librustphp_settings` (feature
and dependency variants of the last two days); the daily `cargo-sweep` timer and the
variant pruning remove the stale ones.

`/root/.cache/cargo-xwin` (5.6 GB) holds two independent toolchain caches:

| Directory | Size | Used by | Last read |
|---|---|---|---|
| `xwin/` (MSVC CRT 14.44, Windows SDK 10.0.26100, x86_64 + aarch64) | 1.1 GB | `cargo xwin` default (clang-cl) mode: every local Windows clippy/build | 2026-11-26 (x86_64) |
| `windows-msvc-sysroot/` (prebuilt sysroot for `--cross-compiler clang`, x86_64, i686, aarch64) | 4.5 GB | only `cargo xwin --cross-compiler clang` | 2026-11-15 |

There is one CRT and one SDK version, so nothing old to prune inside `xwin/`.
Reclaimable: `windows-msvc-sysroot/` (4.5 GB; cargo-xwin downloads it again if the
clang mode is ever used), and the aarch64 parts of `xwin/` (`crt/lib/aarch64`,
`sdk/lib/{um,ucrt}/aarch64`, 0.5 GB; release builds for aarch64 run in CI). cargo-xwin
does not notice missing parts (it checks `xwin/DONE`), so a later local aarch64 build
would need `xwin/` deleted and downloaded again.

## Round 2: duplicate variants of the same crate (2026-11-29)

A shared target after normal use held `librustphp_ui` in 16 hashed variants,
`librustphp_settings` in 20 and 82 `rustphp_ui` test files. Cargo hashes every
unit from its package, target, mode, profile, features, flags, toolchain **and the
hashes of its dependencies**, and never removes old ones. One differing
third-party feature therefore re-hashes everything above it. Attribution
(`.fingerprint/*/*.json` of the shared target, and
`RUSTC_BOOTSTRAP=1 cargo <cmd> -Zunstable-options --unit-graph` per command):

| Cause | Effect | Fix |
|---|---|---|
| 23 crates declared `default = []` | `cargo test/clippy --workspace` built them with feature `default`, `cargo build -p rustphp` (`default-features = false`) without: every workspace crate twice | empty `default` removed |
| `rustphp-notebook` had `default = ["python"]` | `--workspace` switched python on in console/debug/run/project/syntax, so PHP-only tests ran a configuration the binary does not have | python opt-in; the notebook test `required-features = ["python"]` |
| `rustphp-syntax` dev-dependency `serde_json` with `arbitrary_precision`, `unbounded_depth` | every test/clippy graph had a different serde_json (and number semantics) than the binary | `arbitrary_precision` behind `rustphp-syntax/cpython-oracle` (its only user); one serde_json feature set in `[workspace.dependencies]` (shared with the dependency-graph work above) |
| `url/serde` only via pep508_rs (python) | url, git2, redis and rustphp-net/-http/-vcs/-db/... differed between PHP-only and python | `url` with `serde` in `[workspace.dependencies]` |
| `verify.sh python` tested a `-p` subset | features unified over the subset: ~400 of 623 units differed from every other build | `--workspace --lib` |
| dependency bumps, `-p <crate>` runs | superseded copies stay until cargo-sweep's 3-day age limit, which a daily-used target never reaches | `scripts/dev/prune-variants.sh` (below) |

Not causes: the scripts (`cargo.sh`, `agent-cargo.sh`, `wt-cargo.sh`, `verify.sh`,
`mac-clippy.sh`, CI) pass no RUSTFLAGS and the same `CARGO_INCREMENTAL=0`;
clippy vs build is inherent (check-mode `.rmeta` vs `.rlib`); worktree paths do not
change hashes (above). After the fixes the unit graphs of `cargo clippy --workspace
--all-targets`, `cargo test --workspace` and `cargo build -p rustphp` (and
`-p rustphp --test binary`) have identical features for every shared unit; the
python graph differs from the PHP-only one only in the crates python changes.

Measured in a private target, `-j 6` on 12 cores, from empty; stages cumulative;
"after" is this branch merged with the dependency-graph work (main 9606df4d). The
before run shared the machine with far more load, so compare sizes; times are
indicative (the after run on the unmerged branch, under load: 414/1116/266/694/237 s).

| Stage | Before (main f426d549) | After |
|---|---|---|
| `cargo clippy --workspace --all-targets` | 0.84 GB, 595 s | 0.83 GB, 237 s |
| + `cargo test --workspace --no-run` | 5.3 GB, 2286 s | 5.2 GB, 703 s |
| + `cargo build -p rustphp` | 6.9 GB, 726 s | 5.8 GB, 170 s |
| + `verify.sh python` (`VERIFY_NO_RUN=1`) | 8.4 GB, 1452 s | 7.9 GB, 397 s |
| + `cargo build -p rustphp --features python` | 10.3 GB, 648 s | 8.7 GB, 116 s |
| total (`du`; target-footprint.sh) | 10.3 GiB / 11.2 GB, 7522 files in deps/, rlib 4.96 GB | 8.7 GiB / 9.5 GB, 6051 files, rlib 3.27 GB |
| copies of `librustphp_settings` / `librustphp_ui` | 10 / 10 | 4 / 10 |

The python leg now also builds and runs the UI/CLI/LSP python lib tests (+0.5 GB
of executables, more coverage) and still comes out smaller. What still builds
`rustphp-ui` twice per configuration is the profile: `[profile.dev]` compiles it at
opt-level 1, `[profile.test.package.rustphp-ui]` at 0 (about 0.65 GB and most of
the `build -p rustphp` stage's time; `[profile.*]` is outside this change).

Verified on the merged branch: `verify.sh all` php leg 6758 passed / 0 failed (121
targets); python `cargo test --workspace --lib` 7978 / 0 (42 binaries); strict clippy
for x86_64-pc-windows-msvc (cargo xwin) and aarch64-apple-darwin (`mac-clippy.sh`).
The newly included python UI lib tests contain a TMPDIR-length-sensitive snapshot
(`ui_snapshot_tests::status_bar_on_fixture_project`: the elided project path's byte
range); it passes with the usual `TMPDIR=/tmp/rustpy-work/tmp` and fails under a longer one.

`cargo test -p <crate>` still unifies features over that crate alone (e.g. `-p
rustphp-settings` differs from `--workspace` in 18 dependencies: serde `rc`,
serde_json `preserve_order`, log `std`, ...), so per-crate runs keep their own
variant. Cargo's workspace feature unification (`resolver.feature-unification`) is
still unstable on 1.99 (`-Zfeature-unification`); the stable remedy would be a
generated workspace-hack crate. Instead, superseded variants are pruned:

`scripts/dev/prune-variants.sh [--delete] [--keep-hours N] [TARGET_DIR]` groups the
units in `.fingerprint/` by everything except their dependency hashes and keeps,
per group, the most recently used variant and any used in the last 24 h ("used":
build time, or the access time of the fingerprint hash / dep-info files that Cargo
reads on each freshness check). It skips profiles whose Cargo lock is held.
`target-footprint.sh` reports what it would remove; the daily sweep
(`rustphp-tools/sweep.sh`) runs it with `--delete` after `cargo sweep --time 3` and
`cargo sweep --installed`. On the shared target (2026-11-29) it found 3.6 GB of
superseded variants (3726 entries) with `--keep-hours 0`.

