# Contributing

Read `AGENTS.md` before changing source. Feature implementation is currently
prioritized over executing verification: author meaningful regression fixtures,
keep verification deferred, and do not turn a source-only change into an implicit
build, tool installation, benchmark or GUI run. The orchestrator owns integration,
roadmap status and publication. Never claim a check passed because its fixture exists.

Use an existing linked-worktree root and the one shared Cargo target. Build and test
from a worktree with `scripts/dev/wt-cargo.sh <cargo args>`: a build run directly in a
worktree against the shared target can reuse artifacts compiled from another
worktree's sources. Verify with `scripts/dev/verify.sh [php|python|all]`. Check disk use
with `scripts/dev/target-footprint.sh`. Heavy examples need `--features dev-examples`.
Tests must not leave temporary files behind: `scripts/dev/tmp-leak-check.sh <crate>` runs a
crate's tests with an isolated TMPDIR and lists what is left.
Every crate defaults to PHP-only: plain `cargo test --workspace` is the product
configuration; the python configuration is opt-in (`scripts/dev/verify.sh python`).
Details and measurements: [build-footprint.md](build-footprint.md). Keep feature
ownership disjoint, commit explicit source/test/documentation paths, and preserve
other workers' changes. Do not copy caches or create new top-level temporary roots.
For a patch, explain the observable trigger/result, the authority or safety condition
being protected, fixtures added and checks actually performed. Document limitations
and required external tools instead of hiding an unsupported branch behind a UI flag.

Add tests at the narrowest meaningful public consumer. Parser tests should assert
lossless source and valid diagnostics, semantic fixtures should exercise inference
and navigation/completion where relevant, formatter fixtures should assert syntax
and idempotency, and multi-file refactor fixtures should check every changed file
and stale/read-only rejection. Test cancellation after delivery suppression as well
as before worker launch. A copied algorithm tested against itself is weak evidence.
Do not record screenshots containing secrets, machine-private paths or account data.

Use the existing headless egui fixtures for geometry/events/semantics. Native GUI
captures complement them; they do not replace assertions. Goldens need a documented
input/provenance and intentional review, not an automatic accept-all update. External
corpora and fuzz findings must retain applicable licenses; minimize a crash into a
small regression fixture. Do not add downloaded corpora or generated build output
without agreement. `qa/` tooling is separate from normal IDE dependencies.

The final verification environment and commands are in [quality.md](quality.md).
Respect its two-core/job/thread limits and run expensive gates serially. Update the
user guide and regenerate the [keymap reference](keymap.md) when changing public
behavior. Review [release.md](release.md) before preparing artifacts. CI and release
workflows are disabled source recipes; enabling them or publishing requires an
explicit operator decision. No source-only contribution implies publication consent.

For authorized final gates, use `python3 scripts/quality.py <stage> --execute`
from the existing resource envelope. The wrapper refuses unallocated/user-profile
`TMPDIR` paths, retains isolated child gate outputs, disables Cargo network access
and Rustup automatic installation, and preserves the shared target. Provision
reviewed dependencies, toolchains and the advisory database separately; a missing
tool or corpus is a gate failure. Never grow tracked fuzz seeds in place.
Native GUI captures must go through the unchanged `scripts/smoke.sh` Xvfb path,
with isolated fixture settings and `RUSTPHP_SMOKE_UNTRUSTED=1`; its fixed debug
binary and software renderer are not hardware-rendering acceptance evidence.
