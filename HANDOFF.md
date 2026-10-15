# RustPy handoff — 2026-10-15

Continue `/root/rustpy` until all 291 roadmap items are complete, the review backlog has no OPEN findings, and Main is pushed with final strict Clippy and full tests passing. The paused branches and historical QA repairs already have accepted checkpoints.

## Current priority

The user's latest priority is to finish and integrate feature implementations first. Defer all test suites, GUI checks, performance workloads and completion verification until the final stage. Use a minimal compile only if it is needed to unblock integration. Keep `[~]` until verification passes and annotate source-complete rows explicitly. Avoid standalone review loops. Keep notes short.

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

## Latest roadmap batch

Narrowing (223), Stubs (224), Project-wide index (225), and Second-press/cyclic completion (239) are complete and marked `[x]`. Independent whole-item source review accepted the implementations and corrective integrations. Strict workspace/all-target Clippy passed at `row163/semantic-rows-223-225-239-strict-v6`; final touched-crate verification `semantic-rows-223-225-239-item-verification-v9` passed **3,134 tests,0 failures,7 ignored across230 targets**, unfiltered. Formatting is clean. Earlier failed runs remain preserved; no full-workspace/native claim is made for this batch.

Stubs select bundled third-party types for untyped interpreter packages while retaining project/custom/sibling/installed-stub/py.typed precedence and actual import availability. Cached files cannot bypass provider precedence; unsaved project buffers and frozen snapshots retain their authority. Missing dependencies keep install fixes; library docs keep distribution metadata. The LSP watcher test now retries only legitimate ContentModified responses within its existing deadlines. The UI test profile avoids optimization/full type debug information, reducing combined compilation from over7 minutes to2m39s; development/release profiles are unchanged.

Historical four-item batch counts were **149 complete,140 partial,2 not started**; it was subsequently published and superseded by the156-complete checkpoint below. The overall291-item goal is unfinished; Root alone commits/pushes explicit owned paths, never the unrelated CSV file.

## Current integration priority

The user's latest instruction is **JUST GET FEATURES DONE FOR NOW**. Finish and integrate feature source first; defer test suites, GUI/performance checks and completion verification until the final stage. Use a minimal compile only when required to unblock integration. Do not start additional review cycles. Root AGENTS.md records this policy, superseding the earlier per-item verification schedule.

The current `roadmap/type-completion-highlighting` source has already passed the relevant eight-crate run: **3,217 tests,0 failures,8 ignored across246 targets**, `row163/semantic-type-completion-highlight-items-verification-v3`. Final strict workspace/all-target Clippy passed in `semantic-type-completion-highlight-items-strict-v8-capped`: two CPU cores,2 Cargo jobs,2 Rayon workers,2 test threads,niceness10. Independent source reviews and formatting passed. Seven whole items are now marked complete: Type221, Python/bundled highlighting230/231, TextMate232, Color scheme234, Basic237 and Completion UI240. Counts: **156 complete,133 partial,2 not started**. Performance227 remains partial; never claim the terminated million-line test passed. Published Main790f78d13734130e614d8a7c20a77aee9189a8ea is verified against the remote; workflow379928567 remains disabled_manually. Root now works on integration/roadmap-feature-buildout, where subsequent source branches are merged without new suites. This integration branch is not yet verified or pushed.

## Feature branches and workers

All source worktrees are nested under `/tmp/rustpy-tab-policy-source-preparation-20261013/worktrees/`; no build/cache copies. The following forty-six whole-item implementations have been merged one at a time into `integration/roadmap-feature-buildout`, with final verification deferred:
- Inspection infrastructure245: HEAD424cf9bb (af0fbdfb plus supplemental suppression, effective highlighting, explicit-run Apply-all fixes).
- Syntax/compatibility246: HEADa3c20843, modern feature versions, legacy APIs and compiler context; fourteen grouped fixture functions.
- Import intentions255: HEAD85b787f2, alias capture/rebinding, shared-line, globals, exports, namespace and symlink controls.
- String intentions256: HEADcec2c5d1, decoder-backed conversions and eleven fixture functions.
- Declaration263: HEADcbeafcd2, including validated relative/keyword import string targets.
- Implementation/Super/Type264: HEADcec64efa, including exact declaration identity and method-kind controls.
- Structural search272: HEADba614abd, saved templates, filters, matching/replacement/inspection routes.
- External formatters296: HEAD8abbc647, five tool adapters, settings/actions, cancellable publication/Ruff diagnostics/save integration.
- File Structure268: HEAD5b0baad5, shared popup/tool model, inherited members, sorting/filtering/grouping/autoscroll and Project view members.
- Control-flow intentions257: HEAD626afaed, transformation providers and twelve fixture functions.
- Search Everywhere265: HEAD553cc875, full provider tabs, activation, filtering, previews, pins, abbreviations, calculator and local learned ranking.
- References/names247: HEADa5448be5, declaration/value checks, canonical string/super references, exports, import cycles/order and lexical cleanup; eleven grouped fixture functions.
- Completion extras241: Roota1c664b0+2430abdb, syntax-based logical-statement completion, comment/string preservation, multiline closing brackets, file indentation and one-step undo; existing lookup templates/callable/comments providers retained.
- Find Usages270: HEADe97b5784, scopes/options, grouped tree, filters/exclusions, preview, pinned sessions/rerun/export, actual selected-row navigation; seven fixture functions.
- Related navigation266: HEAD7f4345a1, canonical template/test navigation, Select In destinations, selected Project/Structure/Find/Git F4, right split and strict line/column navigation. Its required270 API is merged.
- Definitions/signatures258: HEAD5f1c12b2, type hints/comments/modernization, creation and call/signature repairs, class/docstring generation and exception/async/default intentions. Typed UI actions reuse safe project refactorings; newly supplied arguments are preserved when their parameter is added. Eighteen fixtures written, not executed.
- Intention preferences261: Rootcabf1c9d, actual before/after diffs in settings and popup, persisted bulb/preview controls, conflict-aware Fix All batches with stale-cache and suppression guards.
- History267: HEADf18a85d7, tool-window layout capture/restore, per-document/inactive-editor change tracking, Last Edit cycling, changed/edited/recent routes and preferences.
- Hierarchies269: HEADbf4d9571, captured-origin/scope/base selection, pinned history, semantic dependencies, diagram toggles and SVG image export.
- Breadcrumbs274: Root3607f7e2, lexical sibling popup, configurable top/bottom placement, actual navigation/history/Context Info fixtures.
- Type checking248: HEAD293145b3, protocol/argument/return/assignment/annotation/declaration/formatting/exception checks,29 registry entries and20 grouped fixtures.
- Security251: HEAD0522cc98, all named security families, canonical import/receiver and alias/shadow guards, profile options and quick fixes;11 grouped fixtures.
- Editor intentions259: HEAD52a2db0a, typed context actions for refactor/test/injection/inspection/requirements/URL/PEP/color/constant routes;10 fixtures.
- Find/Replace271: HEAD20e2729a, shared captured scopes, masks/context/multiline/regex, background results, retained/pinned profiles, exclusions and checked selected/all replacement;8 fixtures. Its273 dependency is merged.
- Refactoring preferences289: Rootfd99873b, fresh-alias qualified imports or from-imports via actual Move planner, document-owned refactoring history tags and stale-safe Undo confirmation shared across splits. Existing in-place/dialog and comment/string preferences remain connected.
- Indentation299: Rootc8d587a3, custom per-file space sizes, EditorConfig enable switch and shared EditorSettings.editorconfig_for(path) used by editing, formatting, templates and save consumers.
- Prose/Join300: Root72298707, syntax-confirmed comments/docstrings, section/directive guards, file margin, single-quote docstring conversion; Python Join Lines preserves comments, dedents, clauses and raw literal semantics, using semicolons for independent statements.
- Shared scopes273: HEAD363a117e, bounded patterns and captured predefined/custom context, persistence/editing/colors and shared Find/inspection/TODO/Project View consumers. Its required275 consumer is now merged.
- Project View275: HEAD7d98a80c, views/options/scopes/colors/badges, package/library projections, selection/clipboard/DnD, target-bound context operations and import-aware physical moves;9 fixtures, plus package-flattening follow-up.
- Refactoring infrastructure278: HEAD04dff638, captured preview/Do Refactor, paired source/stub Rename, injected-fragment edits, actual in-place transactions, coordinated text/filesystem Undo with exact poststate guards. Bounded filesystem Undo refuses opaque/symlink/read-only/oversized captures before applying an operation without recoverable history;8 fixtures.
- Change Signature280: HEAD99e366f6, annotations, star kinds, self/origin guards, overriding declaration/body/call propagation, incompatible-layout conflict refusal and actual Preview;6 fixtures.
- Extract281: HEADdb9cdfdc, typed dialogs and planners for field/parameter/callable destinations, inputs/outputs/duplicates/generator delegation, caller/override propagation and optional superclass/module routes;10 fixtures. Unsupported scope/control transfers report conflicts.

- Style/naming249: HEADe49664d3, merge4f386faa; licensed bundled pycodestyle2.14 via trusted isolated Python with single-child/time/output limits, Rust fallback, naming/overrides/docs/conventions/metrics/duplicates and settings/profile/CLI/LSP wiring;18 fixtures unexecuted.
- Safe Delete285: HEADf335e07c, merge8a5adf17; captured symbol/attribute/parameter/module/file plans, caller/override/import/export updates, usage/edit preview and Delete Anyway, freshness/read-only controls and common filesystem Undo;8 fixtures unexecuted.
- Docstring generation305: Root118282b3; independent persisted return-type stub option, style-aware structured parameter field synchronization after Change Signature, Epytext/Google/NumPy/reST rename ranges and preserved surrounding prose;8 added fixtures unexecuted. Existing Enter/stub/raises/style generators remain the shared authority.

- Move283: HEAD524049b1, merge9111b82f; module/package/symbol dependencies and exports, qualified/imported usages, callable compatibility bridges and typed receiver-class transfers, captured destination UI and shared Project/DnD preview;10 unexecuted fixtures.
- Inline282: HEAD98be8f61, merged0048e8d; all/this/keep, constants/parameter/property/function/method/super planners, evaluation-preserving binding and conditional return/local-effect expansion, common Preview/Undo;8 unexecuted fixtures. Unsafe dynamic/complex control/default cases report conflicts.
- Docstring preferences304: Root3a703880; persisted independent per-project format/Analyze DOC overrides, bounded loaded-project auto detection, UI/CLI/LSP and immutable snapshot policy, inference/doc inspection consumers retain annotations/type comments;3 unexecuted fixtures. Also adds305 opening-line field preservation fixture.

- Code-style schemes292: HEADfbba1ec9 afterc4fdca06, mergec474de64; named/Default/Project deep snapshots, presets/copy/rename/import/export, shareable project scheme, per-language indentation consumers, EditorConfig, VCS/saved changed-line filtering, markers/scope exclusions/keep policies shared by UI/CLI/LSP. Twelve unexecuted fixtures; unpreservable external-engine policies refuse explicitly. Format→settings and LSP→vcs lock edges are included.
- Member refactorings286: HEAD38dc91f0, merge2ec20ece; physical ClassRef chooser/destinations, selected subclasses, member dependency/conflict controls, abstract conversion and canonical abc/Make Abstract, shared Preview/Undo. Nine unexecuted fixtures. Root retained current Move, Safe Delete and Extract routes when discarding their superseded member-dialog versions.

- Rename279: HEAD4563473c, merge87dc1d68; hierarchy/parameter-family propagation, protected dunders, captured scopes and text options, related files, paired source/stub relocations and source-bound Django context/URL/template-block identity;17 unexecuted fixtures.
- Convert287: HEADba94c8fe, merge30fe2ed6; package/module paired stubs/relative imports, function/method/static routes, field/property/factory, boolean usages, dataclass/NamedTuple, explicit arguments, API maps, comprehensions and aliases;12 grouped unexecuted fixtures. Unsafe dynamic/evaluation-changing plans report conflicts.
- Python style293: HEADb5cd3385, mergedabd4c14; eight real settings pages, CST spacing/wrapping/alignment/blank/quote policies, configured imports, guarded arrangement and editor generation consumers;14 unexecuted fixtures. Black corpus conformance remains its separate295 item.
- EditorConfig301: Root69fed54a and782c5362; bounded matcher (nested choices, numeric ranges, escapes), lossless config document/completion/diagnostics, unsaved target preview with origins, shared spelling/file-save policy and explicit final-newline removal. Python style keys/values now derive from293 metadata;11 new fixtures are unexecuted. Inspection snapshots freeze effective properties. Includes304 supplemental docstring analysis gate correction.
- Documentation rendering306: HEAD3859e027, merge9e929a38; shared QuickDoc/inline blocks, semantic roles, bounded local images, owned/stale-safe links and editor section navigation;7 new unexecuted fixtures. Remote images are not fetched.
- Framework/tool250:99ba462f→865950a7→7f9b64b3, final merge4ce887a3; package/interpreter/test/web/config consumers, actual captured JSON Schema with cache-only retrieval, SchemaStore snapshots, trusted Django/pytest catalogues, shell/JS/SQLite/selected sqlglot dialect services, actual Sphinx/Docutils validators and FastAPI/Pydantic/Flask/SQLAlchemy model checks. Services require installed tools and trusted saved projects; dynamic/unavailable facts remain unknown. Root retained all301 locale/doc gates, frozen cache identity and newer style hooks. Lockfile reconciled by dependency-resolution-only Cargo (22 additions, no builds/tests or existing package upgrades).

Reformat294 orchestration57276a94 is integrated asbf177796 (dialogs/scopes/background checked plans, Preview/Undo/save policies;9 unexecuted fixtures), but injected SQL/HTML/YAML formatters are still in progress. Do not count294 whole yet.

Shared refactoring boundary2a519485 now begins outer Document transactions, stops at the first operation failure, restores captured disk bytes/tree and rolls back editor changes before publishing tab/path/navigation/Git side effects. Poststate capture also precedes history publication. Bounded capture failure refuses the plan; rollback errors are surfaced. Two deterministic late-Create failure fixtures cover earlier edits, moves and deletions without execution. Document handles correctly use `.share()`.

Root resolved all merge conflicts, keeping the new usages and structure module implementations instead of their superseded App methods, and preserving all intention providers, inspection policy plus structural library fingerprint, batch/apply-all structural inputs, per-file highlighting level and external diagnostic state. Root preserved both the per-document history observer and pending Select In, combined recent-file and related-navigation menu routes, registered new compatibility inspection codes, retained unsuppressible compiler errors in Syntax highlighting, and preserved structural-rule inputs during Apply-all. A meaningful cross-feature fixture was added without executing it. Integration hooks are committed as7c68e275; the sixteen new reference/name inspection codes have central registry metadata so profiles and cleanup can expose them. No test suites, Cargo checks, GUI or performance workloads have run for these forty-six whole-item integrations. Cargo dependency resolution only reconciled the framework/schema lockfile; no compilation ran. They remain partial until final verification; source changes and fixtures are committed locally, not claimed runtime accepted.

Shared scope dependencies are fully integrated:273 →271 →275. Refactoring dependencies are integrated in order:278 →280 →281. Root resolved both provider registrations and retained all shared APIs. CLI type-profile grouping now follows central metadata for the newly added type contract IDs (729c6922), avoiding accidental classification as code smells. No standalone source-review or execution gates were started.

Maintain five useful source-only workers plus Root, GPT-6.1-sol only. Current jobs: Boundaries Sphinx309; Indexes deterministic Python formatter/conformance source295; Nav QuickDoc sources307; Native Reformat workflows/fragments294; Restore Doctests308. Forty-two linked feature worktree directories exist inside the same temporary root; they contain no build directories. Current source integration is782c5362 before this handoff checkpoint; verified/published Main remains790f78d1. Root owns integration, roadmap/HANDOFF, conflicts and pushes. Agents commit explicit owned paths and never edit Root. Only the shared Cargo target may be used for future resource-capped final verification.

## Temporary directories and disk use

`AGENTS.md` limits **RustPy-related top-level `/tmp` folders to10**, excluding other projects/system folders. Count is10. Use existing roots and isolated TMPDIR for tests/smokes; do not create another top-level RustPy folder.

Cleanup archived and verified231 inactive test/evidence folders, then removed them; archive is `/tmp/rustpy-cleanup-20261013/inactive-rustpy-runs-20261015-v1.tar.gz`. Old evidence resolves by archive basename/relative path. Support folder relocation mappings are in `support-folder-relocation-receipt-v1.json` under cleanup. Both Git checkouts and unfinished source preparations remain intact.

Exactly457 obsolete single-link test executables were removed under the target lock, recovering **53.12GiB**. Protected latest binaries and source/library files were retained. Receipt `obsolete-executable-removal-20261015-v1.json` and its exact-path journal are under cleanup. Do not re-credit earlier separate cleanup.

Only shared Cargo target: `/tmp/rustpy-insight3-fix/target`. Existing runner `row163/run-cargo.py` isolates private config/XDG and TMPDIR under `/tmp/rustpy-cleanup-20261013/t/<phase-hash>`, unsets real displays, closes stdin, uses2 jobs/no incremental, two Rayon workers, two Rust test threads, two-core CPU affinity and reduced priority, and checks disk/fsync. Root runs Cargo serially; no source edits during a verification actor. Agents hand off source commits at whole-item implementation boundaries; Root integrates them while all execution remains deferred to the final stage.

Unrelated user file `crates/rustpy-ui/src/app/csv_route.rs` must remain untouched, untracked and excluded from commits (SHA25681bba00a572b449e2dceabb992f60ad1de8a5fabcaf35c0dd1b80533c3cd8fc3). Other projects, including Mudds startup/shipyards, are outside RustPy ownership.

## Resource incident

The unrestricted million-line test used about20 logical CPUs and made the user's PC unresponsive; it was already killed when Root checked its exact PID. Its runner ended101/SIGKILL, not a successful benchmark. The process is absent. All future authorized verification must use the updated runner's two-core affinity,2 build jobs,2 Rayon workers,2 test threads and reduced priority. Performance workloads are deferred until final verification with the user's latest feature-first policy. Historical runner hashes remain evidence of their original runs.
