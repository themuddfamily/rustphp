# RustPy handoff — 2026-10-15

Continue `/root/rustpy` until all 291 roadmap items are complete, the review backlog has no OPEN findings, and Main is pushed with final strict Clippy and full tests passing. The paused branches and historical QA repairs already have accepted checkpoints.

## Current priority

The user wants the roadmap implementation finished within about 24 hours. Follow `AGENTS.md`: implement each whole roadmap item, then perform its relevant verification once. Keep `[~]` until implementation and required verification pass. Avoid repeated helper-level review/test/report cycles. Full workspace and broad GUI checks belong at integration/release unless the item requires them. Keep notes short.

Use GPT-6.1-sol only. Reuse existing agents with disjoint files; do not start additional agents without renewed user direction. Never open the IDE on the real display: GUI checks use unchanged `scripts/smoke.sh` under Xvfb. CI workflow379928567 in themuddfamily/rustpy is **disabled_manually** at the user's request; keep it disabled.

## Accepted checkpoint

Code **9c8a2fe33702491dec69618cba58e2b5a5688835** implements builtin class/as match subject/capture narrowing, finite integer Literal coverage with mutation guards, and Never argument checking through stable import aliases. It also bounds the directory picker's long path label and fixes a path-dependent workspace-error assertion. Exactly20 Rust paths,18 new test functions. Whole Narrowing remains unfinished.

Accepted checks: strict workspace/all-target Clippy; full workspace **4867 passed,0 failed,21 ignored across323 primary targets**, plus one separately counted configured-Git helper; ten doctests; desktop build. All18 added functions passed unfiltered. Fresh36-file CLI preserves all312 prior records and passes all15 new anchors. Two personally and independently viewed Xvfb captures show all27 Never and32 Match source lines and all15 required anchors. Original partial screenshot and failed gates remain preserved.

Desktop SHA256: `da78785f080b8e5325c1a0683661a3d05dac2d5d43ee3bc400abbadd0851e12a`. Smoke path and shared-target path are hardlinks to that binary. No executable copy or new workspace was created.

Evidence base: `/tmp/rustpy-tab-policy-source-preparation-20261013`.
- Current inventory, bindings and independent acceptance receipts: `next-type-system-generics/narrowing-gap-proposals/literal-membership-complement/`; key receipts `independent-next20-final-strict-full-workspace-v1-review.json`, `independent-next20-docs-build-final-CLI-review-v1.json`, `independent-next20-final-native-staged-integration-review-v1.json`.
- Gates/captures: `row163/narrowing-next20-*`; final Never capture is `never-native-capture-v2`, Match `match-native-capture-v1`.
- The previous full gate had three failures. Long-path UI failures are repaired and pass both original-long-TMP full UI and final full workspace. Plugin ETXTBSY passed replay/final full; its historical cause is unproved.
- Detailed pre-condensation handoff preserved exactly as `literal-membership-complement/handoff-before-next20-condensation-20261015.md` (SHA2567d1c51b263ba31344ba99c0bbc26d2d65530ac23a67ef16243a4fa6630d6da18). Older accepted history remains in Git and roadmap status entries.

Check `git status` and remote Main before continuing; agents' next implementation changes can be dirty and are not covered by this checkpoint. Root alone commits/pushes explicit owned paths. Never `git add -A`.

## Active implementation ownership

- `restore_round_resume_sol`: remaining Narrowing patterns/exhaustiveness; owns `narrow_match.rs`, `match_support.rs`, `narrow.rs`, `flow.rs` and necessary flow helpers. Fix the earlier V2 field-writer/descriptor authority gaps; do not blindly install the blocked proposal. Coordinate enum API with Boundaries.
- `foundation_boundaries`: actual enum provider values and shared pure captured enum identity model; owns `infer.rs`, new enum helpers. No raw integers as enum identity, no live Inferer in Flow. Integrates Indexes' precise stub-annotation bridge in its owned infer.rs.
- `foundation_indexes`: complete Stubs row; owns `module.rs`, `typeshed.rs`, semantic `build.rs`, `stub_docs.rs`, imports helpers and new stub annotations. Implement complete-versus-partial PEP561 fallback, third-party bundles and missing comment/docstring annotation consumption.
- Root: integration, `lib.rs` module registration, roadmap/HANDOFF/backlog and Git. No other agent edits these. Existing independent reviewers can review completed whole items briefly; no new agent/worktree is needed.

Current roadmap counts: **145 complete,144 partial,2 not started**. Do not mark an entire row from a scoped fix or claim unrun checks passed. Mark implementation complete/verification pending explicitly when appropriate.

## Temporary directories and disk use

`AGENTS.md` limits **RustPy-related top-level `/tmp` folders to10**, excluding other projects/system folders. Count is10. Use existing roots and isolated TMPDIR for tests/smokes; do not create another top-level RustPy folder.

Cleanup archived and verified231 inactive test/evidence folders, then removed them; archive is `/tmp/rustpy-cleanup-20261013/inactive-rustpy-runs-20261015-v1.tar.gz`. Old evidence resolves by archive basename/relative path. Support folder relocation mappings are in `support-folder-relocation-receipt-v1.json` under cleanup. Both Git checkouts and unfinished source preparations remain intact.

Exactly457 obsolete single-link test executables were removed under the target lock, recovering **53.12GiB**. Protected latest binaries and source/library files were retained. Receipt `obsolete-executable-removal-20261015-v1.json` and its exact-path journal are under cleanup. Do not re-credit earlier separate cleanup.

Only shared Cargo target: `/tmp/rustpy-insight3-fix/target`. Existing runner `row163/run-cargo.py` isolates private config/XDG and TMPDIR under `/tmp/rustpy-cleanup-20261013/t/<phase-hash>`, unsets real displays, closes stdin, uses4 jobs/no incremental, and checks disk/fsync. Root runs Cargo serially; no source edits during a verification actor. Agents should stop at a complete-item boundary for Root's single relevant verification pass.

Unrelated user file `crates/rustpy-ui/src/app/csv_route.rs` must remain untouched, untracked and excluded from commits (SHA25681bba00a572b449e2dceabb992f60ad1de8a5fabcaf35c0dd1b80533c3cd8fc3). Other projects, including Mudds startup/shipyards, are outside RustPy ownership.
