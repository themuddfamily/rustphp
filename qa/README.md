# Authored quality harnesses

See [the quality map](../docs/quality.md). These are unexecuted source additions;
normal workspace tests do not automatically build this independent Cargo workspace.
No external corpus is downloaded. Fuzz seeds are original unfinished/valid editor
sources, not copied third-party files. The type-conformance subset is original and
intentionally bounded. Formatter runtime code remains owned by `rustphp-format`.

`Cargo.toml` owns semantic/corpus integration tests and Criterion benchmarks.
`fuzz/Cargo.toml` owns the libFuzzer target. `deny.toml` is applied to the main
workspace. `ui-smoke.txt` is a native scripted-input recipe, not a snapshot oracle;
the UI snapshot oracle is described below.
Use final verification to resolve dependencies, author lockfiles if retained, run
these harnesses, and triage failures without silently weakening assertions.

The final execution wrapper `scripts/quality.py` requires an existing shared target
and an existing nested `TMPDIR` inside an allocated RustPHP temporary root. It
creates only isolated child gate directories, including RustPHP/XDG settings and
logs, and never redirects Cargo to a new dependency cache. Cargo is offline and
Rustup automatic toolchain installation is disabled; provision reviewed dependencies,
nightly/cargo-fuzz, cargo-deny and its advisory database explicitly before execution.
The deny gate disables advisory fetching. Missing tools/data are failures, not skips.

The independent QA workspace has `default = []`: syntax, semantics, formatter and
inspection dependencies disable their inherited Python defaults. Its default tests
exercise `rustphp_syntax::php`, `rustphp_semantic::php`, native PHP inspections and
`rustphp_format::php`. Original sources live in `tests/fixtures/php/`; authored
inspection output is in `tests/goldens/`. The subset covers native declared and
nullable types, inherited constructors, physical anonymous-class members, an
inspection diagnostic/overlay golden, parser losslessness, formatting structure,
comments and idempotence. It is not upstream PHP, PHPStan or Psalm conformance.

Declared valid-source roots must each contribute a regular `.php`, `.phtml` or
`.inc` file. The ignored parser corpus gate rejects symlinks/nonregular inputs,
non-UTF-8 sources, files over 2 MiB, roots deeper than 32 levels, more than 4096
files, and batches over 64 MiB. Exceeding a bound fails rather than silently proving
a subset. Set `RUSTPHP_VALID_CORPUS_DIRS` explicitly; no corpus is downloaded and no
PHP source/interpreter is executed.

The default fuzz target is `php`, with original valid/unfinished PHP seeds in
`fuzz/corpus/php`. It checks lossless parsing and successful-format syntax and
idempotence, plus the public program/comment fingerprint for pure PHP. Mixed HTML
uses the formatter's checked HTML-fragment contract, not an independent raw-HTML
byte oracle. Fuzz output and crash artifacts go to the isolated gate directory;
tracked seeds are secondary read-only inputs. Criterion defaults to native PHP
lexer/parser/formatter sources of 10, 100 and 1000 distinct functions.

Inherited `python_*` Rust tests and the Python fuzz target remain behind
`--features python`. `scripts/quality.py --python` explicitly selects them:
`corpus --python` uses `RUSTPHP_PYTHON_VALID_CORPUS_DIRS`; `fuzz --python` selects the
Python target; `bench --python` adds the inherited Python benchmarks. Existing
`oracle-valid` / `oracle-mutation` are Python-only and refuse to plan or run without
`--python`, declared `RUSTPHP_CORPUS_DIRS` and an available explicit
`RUSTPHP_CORPUS_PYTHON`. They do not serve as a PHP oracle. All these contracts are
authored source; execution and lockfile refresh remain centrally deferred.

## Standalone no-Python dependency isolation (final verification)

Workspace tests intentionally permit Cargo to unify a dependency's Python feature
through another selected member, even when the CLI, formatter, refactor or search
crate's own feature is off. Their native PHP assertions still run in that graph. A passing workspace
fixture therefore does **not** establish standalone Python isolation.

Run all four strict gates separately from the repository root, using the existing
shared `CARGO_TARGET_DIR` and isolated nested `TMPDIR`. The explicit marker requires
the actual Python parser to reject source with its feature-unavailable diagnostic;
a normal or dev dependency that enables Python makes the strict gate fail. Do not
set this marker for the feature-unified workspace suite. Commands are deferred to
final verification and run serially under the shared Cargo lock and two-core cap:

```sh
flock --exclusive /tmp/rustpy-work/cargo.lock taskset -c 0,1 nice -n 10 \
  env CARGO_BUILD_JOBS=2 RAYON_NUM_THREADS=2 RUST_TEST_THREADS=2 RUSTPHP_EXPECT_PYTHON_ISOLATION=1 \
  cargo test --locked -p rustphp-cli --no-default-features --test cli -- --test-threads=2 no_default_isolation::
flock --exclusive /tmp/rustpy-work/cargo.lock taskset -c 0,1 nice -n 10 \
  env CARGO_BUILD_JOBS=2 RAYON_NUM_THREADS=2 RUST_TEST_THREADS=2 RUSTPHP_EXPECT_PYTHON_ISOLATION=1 \
  cargo test --locked -p rustphp-format --no-default-features --test format -- --test-threads=2 no_default_isolation::
flock --exclusive /tmp/rustpy-work/cargo.lock taskset -c 0,1 nice -n 10 \
  env CARGO_BUILD_JOBS=2 RAYON_NUM_THREADS=2 RUST_TEST_THREADS=2 RUSTPHP_EXPECT_PYTHON_ISOLATION=1 \
  cargo test --locked -p rustphp-refactor --no-default-features --test no_default_isolation -- --test-threads=2
flock --exclusive /tmp/rustpy-work/cargo.lock taskset -c 0,1 nice -n 10 \
  env CARGO_BUILD_JOBS=2 RAYON_NUM_THREADS=2 RUST_TEST_THREADS=2 RUSTPHP_EXPECT_PYTHON_ISOLATION=1 \
  cargo test --locked -p rustphp-search --no-default-features --test search -- --test-threads=2 no_default_isolation::
```

Retain all four standalone logs alongside the workspace result; neither replaces the
other. These gates execute no GUI, interpreter, corpus or performance workload.

## UI snapshots

`crates/rustphp-ui/src/ui_snapshot.rs` renders IDE surfaces through the real `IdeApp`
drawing code in a headless `egui::Context` (no window, no GPU): fixed screen size,
1x scale, an explicit theme and only the bundled fonts. After a few settling frames
one simulated second apart, the captured frame's paint output is reduced to a text
digest — one line per visible rectangle/line/path/mesh and per text galley, with
whole-point positions, exact colours and merged style runs (font family/size/colour)
— and compared with `qa/goldens/ui/<name>.txt`. The same frame is rendered twice and
must digest identically, so nondeterministic surfaces fail loudly rather than flake.
Machine paths (the temporary fixture project) are replaced by `$PROJECT`, and
status widgets fed by background jobs or the host (interpreter, Git, indexing,
memory, updates) are hidden. Surfaces live in `crates/rustphp-ui/src/app/ui_snapshot_tests.rs`:
status bar and project view on a fixture project, the editor with highlighted
PHP (plus a Python-feature-only snapshot), the Settings › Editor › Code Folding page and the Go to Line dialog.

    cargo test -p rustphp-ui ui_snapshot                       # compare / create missing
    RUSTPHP_UPDATE_SNAPSHOTS=1 cargo test -p rustphp-ui ui_snapshot   # rewrite goldens
    RUSTPHP_REQUIRE_SNAPSHOTS=1 cargo test -p rustphp-ui ui_snapshot  # CI: missing fails

A missing golden is written and reported as new unless `RUSTPHP_REQUIRE_SNAPSHOTS=1`
is set. A mismatch fails with a unified diff (golden → actual) and leaves the full
rendering as `<name>.new.txt` (git-ignored) for review; accept it by renaming or by
rerunning with `RUSTPHP_UPDATE_SNAPSHOTS=1`. Review golden diffs like code: intended
UI changes (including new Settings pages in the tree) update them, regressions do not.
Goldens are not committed yet: they are generated and reviewed at the final
verification stage, with the resource caps in AGENTS.md and an isolated `TMPDIR`.

## Screen-reader acceptance (Orca, Linux)

`qa/accessibility/orca_acceptance.sh` runs the debug (or `RUSTPHP_A11Y_PROFILE=release`)
binary under Orca on a private Xvfb display inside `dbus-run-session`, so the user's
display and accessibility bus are never touched. Speech-dispatcher output goes to the
ALSA `null` device; what Orca *would* speak is read from its `--debug-file`
(`SPEECH OUTPUT:` lines). Real X key events (xdotool) drive the editor, the Project
tree, editor tabs and Settings › Accessibility (including its "Test notification
announcement" live region), Shift+Tab wrapping inside the modal Settings dialog and a
named Settings › Appearance combo box read with its current value ("Language combo box
English", from the AT-SPI text of the combo box), and Tab / Shift+Tab staying inside the
modal Go to Line dialog; after each step the script also queries AT-SPI for the
focused object (role, name, states) and finally audits the whole tree for unnamed
interactive widgets. Results land in `$TMPDIR/orca-*/` (`report.json`,
`orca-debug.out`, `atspi-tree.txt`, `rustphp.log`; `RUSTPHP_A11Y_SHOTS=1` adds a
screenshot per step). Needs `orca at-spi2-core speech-dispatcher
speech-dispatcher-espeak-ng python3-gi gir1.2-atspi-2.0 xvfb xdotool` (openbox optional).

    TMPDIR=/tmp/rustpy-work/tmp qa/accessibility/orca_acceptance.sh

NVDA (Windows) and VoiceOver (macOS) are not covered.
