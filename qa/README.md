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
