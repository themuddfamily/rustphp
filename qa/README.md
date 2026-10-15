# Authored quality harnesses

See [the quality map](../docs/quality.md). These are unexecuted source additions;
normal workspace tests do not automatically build this independent Cargo workspace.
No external corpus is downloaded. Fuzz seeds are original unfinished/valid editor
sources, not copied third-party files. The type-conformance subset is original and
intentionally bounded. Formatter runtime code remains owned by `rustpy-format`.

`Cargo.toml` owns semantic/corpus integration tests and Criterion benchmarks.
`fuzz/Cargo.toml` owns the libFuzzer target. `deny.toml` is applied to the main
workspace. `ui-smoke.txt` is a native scripted-input recipe, not a snapshot oracle.
Use final verification to resolve dependencies, author lockfiles if retained, run
these harnesses, and triage failures without silently weakening assertions.

The final execution wrapper `scripts/quality.py` requires an existing shared target
and an existing nested `TMPDIR` inside an allocated RustPy temporary root. It
creates only isolated child gate directories, including RustPy/XDG settings and
logs, and never redirects Cargo to a new dependency cache. Cargo is offline and
Rustup automatic toolchain installation is disabled; provision reviewed dependencies,
nightly/cargo-fuzz, cargo-deny and its advisory database explicitly before execution.
The deny gate disables advisory fetching. Missing tools/data are failures, not skips.

Each declared valid-source corpus root must contribute a regular `.py`/`.pyi`
file; directories, symlinks and FIFOs are not source files. Oracle roots must
contribute `.py` files and require an explicit available `RUSTPY_CORPUS_PYTHON`.
Fuzzing writes its first/output corpus and crash artifacts in the isolated gate
directory; tracked repository seeds are secondary read-only inputs. Successful
formatting is checked for syntax, program/comment preservation and idempotence.
These are authored contracts, not measured conformance or execution evidence.
