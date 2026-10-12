# Handoff: continuing RustPy

RustPy is a clone of rustphp PyCharm written in Rust (egui/eframe 0.36). The goal is
**"Create a clone of rustphp PyCharm using Rust: start with a roadmap.md listing every
PyCharm feature, then work through each feature."** `roadmap.md` (added in `c0c3182`) is
that list. This file tells the next agent where the work stands and how to continue it.

## Where things stand (2026-10-12)

- **Published main is verified `5fe68a4317cf26e64238acb59d1a64552a1dffe3` on `origin/main`**, documentation-only after accepted source `c3293be2f13648179b19f1e90bd78d242d29452a`. Strict fresh workspace Clippy passed before that documentation push; production parity with the c329 full gate is exact, `/tmp/rustpy-workspace-published-docs-evidence.json`. Connected workspace persistence and authenticated per-window routing merged sequentially in `96a8f9f`; source parity with independently accepted `4126681` was checked. Exact-main gate63202 closed successfully: formatting, strict locked workspace all-target Clippy, **2,823 passed / zero failed / 17 ignored / 126 targets**, actual desktop launcher build and seven stdio checks. `/tmp/rustpy-workspace-main-evidence.json` holds commands, counts and logs; `/tmp/rustpy-workspace-main-publication.json` records successful push and exact remote verification.
- Fresh main native startup/run and edit/save/run both passed through a byte-identical Xvfb smoke harness. Both captures are VIEWED: startup console shows `CI startup OK`; edited/saved two-line program shows `hello` and `42`, both exit0. Exact file bytes and all tracked-source/launcher/harness pins remain unchanged; `/tmp/rustpy-workspace-main-native/outcomes.json`. Immutable launcher `/tmp/rustpy-workspace-main-native/bin/rustpy` SHA `8b0a9257b40af25163fcafcb1c1942c5eadc25d4131fc1aca9f24029bcb0b773`. Seven touched-crate executable copies remain `/tmp/rustpy-workspace-main-test-pins/metadata.json`; original shared cache paths may change during later builds.
- Connected acceptance includes independent UI703+i18n2, root corrupt-workspace native proof, independent five-case native proof (corrupt bytes, Notebook Exit Cancel/failed Save, pending codec Retry/Discard), and corrected two-window authenticated forwarding/wait proof. All captures viewed and owned actors closed; `/tmp/rustpy-workspace-window-union-independent/replay.metadata.json`, `/tmp/rustpy-workspace-native-green/outcomes.json`, `/tmp/rustpy-workspace-native-independent/outcomes.json`, `/tmp/rustpy-workspace-two-window-native-2/outcomes.json`. Original invalid 30/50-second fixture exceeded the actual 20-second screenshot watchdog; preserve its failure without inferring a routing defect. Teardown warnings remain recorded; no native pending-startup-task claim.
- **The three prior candidate findings are now FIXED at their bounded scopes (detached scroll, reattachment selections, stale restore membership); two newly identified OPEN guarded-Quit findings remain (Store pathname open and UI current workspace-domain guard coverage). Connected full gates/merge and broader restore/Quit functionality remain required. Roadmap remains 81 complete / 208 partial / two blank; all 291 rows remain in scope.** Checked persistence callers, complete-tab Notebook exit predicates, explicit OS-lock release and authenticated routing are merged. Broader previous-window cohort restore and coordinated guarded Quit remain unfinished; service tests do not complete those rows. Four paused branches and prior QA sweep are recorded as complete in the historical evidence below.
- **Editor-layout candidate is clean, source/runtime independently accepted `017caa3c380c352589159885b6e3a2b25024b5cd`**, `/tmp/rustpy-editor-session-ui`, combining schema4fe with actual UI capture/restore. It preserves tab order/pins, caret/scroll, group assignment, both split orientations and fraction, per-group/global focus, detached stable view identity, and outer-frame origin with inner client dimensions. Six meaningful new actual-app fixtures preserve original assertions. Author gate63620 passed formatting, strict UI/settings all-target Clippy, settings86 and UI711 (one existing ignore), `/tmp/rustpy-editor-session-ui-accepted/metadata.json`. Independent full settings86 and UI711 replays passed with unchanged source/wrapper/seven executable pins, `/tmp/rustpy-editor-session-settings-independent/metadata.json` and `/tmp/rustpy-editor-session-ui-independent/replay.metadata.json`.
- Root connected layout gate46262 **closed0**, exact frozen017: formatting, strict full workspace all-target Clippy, **2,839 passed / zero failed / 17 ignored / 127 targets**, actual launcher build and stdio7; `/tmp/rustpy-editor-session-union-evidence.json`. Immutable fresh launcher `/tmp/rustpy-editor-session-union-pins/rustpy` SHA `e6617608d0bdcf9813a7bb2aa7f0a95b37a9abf2583ca53fdeb3a28375cf61d9`, all tracked-source pins and seven UI/settings executable copies retained in metadata there. Actual native initial four fixtures passed orientation/fraction/order/pin/active and exact pins, but detached gamma scroll28 becomes0; this new finding blocks merge and source cause remains under investigation. Actual async21MiB Load completed through its real button/background worker: viewed line581/status601:10, saved caret600/9/scroll580/group1 preserved and file SHA unchanged. Both actual divider changes and fresh reopen passed: side35%→64.91%, stacked62%→42.44%; order/pinning/per-group/global focus preserved. Detached pin/reorder kept actual same native XID0x200008 before/after, bounds/path preserved on reopen; actual Reattach removed child XID and persisted None on fresh reopen. All16 captures viewed, pins unchanged, owned actors closed; `/tmp/rustpy-editor-layout-native/outcomes.json`. Detached scroll remains the sole layout acceptance blocker. Invalid first stacked drag and observer Python input/text mismatch remain preserved as fixture failures. Root isolated `/tmp/rustpy-detached-session-scroll` actual two-render RED40615 closed101: zero passed/one failed, child render kept36/3/28 then root group overwrote scroll0. Original source/immutable executable SHAa53c6691 archived `/tmp/rustpy-detached-scroll-red-source/` and metadata. First rendering-owner/reattachment repair passed focused green41216. Clean candidate6a770a9 adds actual pending-large-file reattach regression; full affected gate72107 closed0: fmt, strict UI all-target Clippy, UI711+i18n2 (713 passed/zero failed/one existing ignore) and actual launcher build. Exact clean6a source/logs/three immutable binaries are archived `/tmp/rustpy-detached-scroll-6a-accepted-gate/metadata.json`. Independent source review found loaded-tab reattachment also clears selection/secondary carets: actual selection-only RED24219 closed101 against unchanged6a production: two selected carets with goal columns become one unselected caret. Exact source/executable/log are preserved `/tmp/rustpy-detached-selection-red/metadata.json`. Clean e3e0c53 adds read-only scroll reanchor, independently source-approved. Actual gate21268 closed0: fmt/strict UI all-target Clippy, UI712+i18n2 (714 passed/zero failed/one existing ignore), actual launcher build; all tracked source and three immutable binaries `/tmp/rustpy-detached-reanchor-gate/metadata.json`, launcher SHA74d1801d. Independent copied runtime75255 closed1: UI711 passed/one failed/one ignored (existing passive_hover wait for stopped+scopevariables at30s), i18n2 passed; exact immutable/source pins unchanged, `/tmp/rustpy-detached-reanchor-independent/metadata.json`. Sparse failure log does not establish its cause; original failed full run is preserved, one fresh unfiltered/defaultparallel replay authorized without source/assert/timeout changes. Fresh unfiltered/defaultparallel repeat51565 passed UI712+i18n2=714/0/1ignore, exact source/immutable pins unchanged, `/tmp/rustpy-detached-reanchor-independent-repeat/metadata.json`; first timeout stays preserved with cause unknown. Five fresh independent native stages passed, all12 actual root/child captures VIEWED: actualchildtop29/saved36/3/28 preserved through Pin/reorder sameXID/bounds/reopen, actual Reattach destroys child and root/finalreopen preserves28/None. Exact pins/owned actors closed, `/tmp/rustpy-detached-scroll-native/outcomes.json`, teardown warnings preserved. Bounded source/runtime/native accepted; final exact full workspace gate/merge pending. Insight3 cache released to QuitUI author. Native repair evidence uses fresh immutable e3 launcher pin and actual byte-identical Xvfb harness; original017 failing native evidence remains untouched.
- Layout failures remain immutable: first93469 new sibling-private helper compilation error; second66768 Cargo standalone target probe consumed polluted inherited null input; runtime88837 new render fixture lacked installed font (settings86 passed; UI707 passed/one failed/one ignored). Final017 installs actual theme fonts and fixes detached outer-position capture, with an actual nonzero-chrome Save regression. `/tmp/rustpy-editor-session-ui-{first,second}-failure/` and `/tmp/rustpy-editor-session-ui-first-runtime/` preserve source, logs and binaries.
- Independently reviewed private `RUSTC_WRAPPER` supplies a fresh closed anonymous pipe only for standalone `-` compiler probes and execs the exact compiler/unchanged arguments; normal compiler-file input is untouched. Original SHA `5b373591f7166b8ec2943e254016beeb46d4ef104050d7c43a1aac11322f8f87`, `/tmp/rustpy-editor-session-wrapper-independent/`. Main copy `/tmp/rustpy-workspace-main-rustc-wrapper.py` differs only in owned probe-log path and is used by the successful Main gate and live layout gate. Never knowingly inspect or change the polluted regular `/dev/null`; parent PIPE alone does not override a descendant null-input target probe.
- Durable WindowSessionStore remains independently accepted `c02809361d0938f2154b1926007c0972fe38b7a8`, settings103 plus Windows GNU typecheck (no Windows runtime claim), `/tmp/rustpy-window-session-independent/metadata.json`. New RestoreCoordinator author owns `/tmp/rustpy-window-restore-coordinator` CLI session module/parser/exports and additive read-only deadline-aware registry presence. Required contract: no recursive child fanout, authenticated live/uncertain presence prevents restore, held exclusive claim, exact checkpoint/runtime generations and logical owner/intent, persisted unknown-before-fork attempt journal, validation before project publication. First frozen restore source60425415 gate75864 closed101: fmt/strict settings+CLI Clippy passed; CLI126 had124 passed/two failed, settings not reached. Original source/logs/executable SHA57701cae retained `/tmp/rustpy-window-restore-coordinator-first-gate-binaries/pins.json`. Failures expose own newborn leased endpoint uncertainty during child polling and a fixture assuming immediate asynchronous Server-drop removal. Old helper was absent and its retained log reports failed0.01s after parent fixture removed config; original OS wait status is unrecoverable. Fresh source adds bounded owned-child waiting, exact cleanup/reaping and transient nonce-bound child publication receipt; no same-project inference is allowed. Exact endpoint IDs/tokens remain memory-only; durable journal carries logical intent/outcome. Intermediate04efec0 gate48149 closed101 at Clippy enum size; subsequentad58a26 gate96758 closed101 on a test-only non-Sync scoped borrow. Preserved repairs produce clean679e4d: gate93847 closed0, formatting/strict settings+CLI all-target Clippy and all210 tests passed. Five immutable executables/source pins and original-test parity remain `/tmp/rustpy-window-restore-coordinator-final-binaries/pins.json`. Stronger independent source review confirms later presence scans omit current accepted token membership, allowing a retired/updated owner’s still-live endpoint. Actual causal RED5dab/65633 failed both child-retirement and primary-update assertions on unchanged679e production; source/log/immutable executable retained. Clean18eadbd checks fresh paired generations, canonical checkpoint and exact current primary/child token on every scan; source independently approved. Fresh author99085 closed0 fmt/strict Clippy/all212 tests, five immutable copies `/tmp/rustpy-window-restore-coordinator-membership-final-binaries/pins.json`. Independent full copied replay accepted212/0/0 with unchanged clean source/five copied executable pins, `/tmp/rustpy-window-restore-independent/replay.metadata.json`; all handles closed/cache released. Connected actual UI integration remains pending. No old failure is relabelled successful. Typed Quit IPC source deadline repair is independently accepted at ipcSHA686a1a0b/instance42b781cc, old tests unchanged; actual runtime waits for registry union/cache. New isolated QuitUI author owns staged guards plus narrow observational workspace/setup/Undo/process-owner helpers and six new actual-app fixtures, source-only/no builds; repair8937f6e renews consent after Save starts a watcher and cancels native close until verified Commit, which sends only Close. Nine actual-app fixtures remain unexecuted; independent review accepted both production repairs and found no background-only fingerprint mutation while UI polling stays frozen. Portable fixture226547 uses actual discovery/probe and is independently source-approved. First actual author gate13516 closed101: fmt passed, Clippy compilation found three wrong pkg_panel field references and three unavailable helper methods; NO tests/build ran, frozen226 source/archive/logs `/tmp/rustpy-quit-ui-author-gate/`. Actual field is packages_panel; author owns narrow typo repair and timestamp-only candidate tracked-source refresh to force dependency checking, content hashes unchanged. Shared-cache freshness hypothesis remains unproven by sparse compilation log alone. Freshf564 gate35064 then closed101 on a new Notebook fixture writing a JSON Value instead of bytes; NO tests/build ran, `/tmp/rustpy-quit-ui-author-gate-2`. Fixture-only e6644d3 serializes/captures exact bytes and preserves all Cancel/model assertions; author6384 closed101 at two new fixture field-reassign Clippy lints; no runtime. Initializer-only repair6c12f0b is frozen, fresh gate81065 live `/tmp/rustpy-quit-ui-author-gate-4`, fmt/strict Clippy passed/full UI compiling. Author identified current workspace-domain guard coverage gap: after gate terminal, preserve artifacts then actual causal regressions and extend observational compact stamp for tool-window layout/recent/roots/expanded/bookmark/BP/watches/interpreter. No runtime acceptance yet. Compact opaque fingerprints and verifier-before-sideeffects contract are required. Separate plugins author has source-only same-file atomic guarded-Quit Store candidate `/tmp/rustpy-guarded-quit-store`, 14 new meaningful fixtures/all original tests byteexact. Independent review found unsafe plain open in sync_published could block on swapped FIFO/follow symlink; source-only repair9cba37c adds nonblocking/nofollow regular FD/inode checks and three bounded FIFO/symlink fixtures; independent source review accepted. Root checked historical settings target `/tmp/rustpy-window-session-store-target` actor-free and granted plugins exclusive/jobs1 actual settings fmt/strict Clippy/full gate, closed-input/fresh-config/accepted-wrapper and source timestamp refresh with bytes unchanged; copied runtime review required after successful closure. Root froze typed QuitIPC with six exact accepted18ead dependencies as9b173be, original IPC/instance hashes unchanged; scoped gate8488 closed0 fmt/strict settings+CLI Clippy/full221 tests; five immutable copies `/tmp/rustpy-quit-ipc-final-binaries/pins.json`. Independent full221/0/0 accepted exactsource/copiedpins, `/tmp/rustpy-quit-ipc-independent/replay.metadata.json`. Af8 cache now root-exclusive exact accepted e3 FULLworkspace gate12942 live (fmt/strict all-target workspace Clippy/full tests/build/stdio7), `/tmp/rustpy-detached-full-gate/`; candidate timestamps refreshed to force dependency rebuild with all tracked content hashes unchanged. current checkpoint alone cannot authorize tx/cohort/UIguard Commit. Parent-directory sync and uncertain post-rename outcome must be handled explicitly. Root will integrate actual UI lifecycle and durable certificate coordination after independent reviews. Prepare must preserve tabs/processes/leases; durable checkpoint precedes idempotent Commit, and pre-checkpoint Cancel/failed Save aborts preparation.
- **Model policy: GPT-6.1-sol only**, including delegated work; explicit user correction overrides attachment Opus. Keep about six active agents including root, disjoint author areas and sequential merges. GUI only actual or byte-identical `scripts/smoke.sh` under Xvfb. Replays use copied immutable binaries, source/original/copied pins before/after, actual closed stdin PIPE, display unset and owned configs. Full goal remains active.

## Historical checkpoints

### Previous detailed checkpoint (superseded by current status above)


- **Published main `96449b7b1a9aadb245d6120929a0e54de7c6c9fe` is verified on `origin/main`.** Strict CI formatting plus independently reviewed setup stdin EOF repair are merged and pushed. Exact-main gate **60592 terminal0**: fmt, strict workspace all-target Clippy, **2,762 passed / zero failed / 17 ignored / 125 targets**, explicit desktop launcher build and all seven stdio checks. `/tmp/rustpy-ci-repaired-main-evidence.json` includes actual commands/counts/logs/binary SHA and verified remote. Actual launcher SHA `72152cdb21ecd7a99931623b5be3e2621ba6acce130baf1ff1eda684d2047d4d`. Fresh two-case Xvfb startup/edit/save/run passed exact bytes and viewed captures, `/tmp/rustpy-ci-repaired-main-native/outcomes.json`; all native/stdio/build/push handles closed. Roadmap **81 complete / 208 partial / two blank**. This current checkpoint is documentation-only after the verified push; the full goal remains active.
- Original CI-main gate **54578 terminal101** at `00bf55a` had **2,760 passed / one failed / 17 ignored / 125 targets**, a setup cancellation fixture with no readiness marker in three seconds. Original logs/immutable executable remain at `/tmp/rustpy-ci-main-first-failure/`; sparse original evidence does not establish its cause. Separately deterministic anonymous-input EOF regression failed old helper before `2469d4f` repair; `/tmp/rustpy-setup-stdin-red/`. Source-independent review and actual core34 + three full setup6 replays accepted the repair, `/tmp/rustpy-setup-stdin-independent/`. Original cancellation deadline/assertions remain, readiness uses a shell builtin and surfaces early errors. Old replays through null-input descendants are excluded from closed-child-input acceptance. Main now passes the complete fresh gate above.
- **Three reproduced workspace persistence/exit findings remain OPEN; caller integration is not accepted yet.** Root actual Xvfb baseline silently overwrote corrupt JSON on normal exit; `/tmp/rustpy-workspace-native-red/corrupt-project.metadata.json` has original/current bytes, viewed capture and archived exact launcher pins. Actual backend and two actual-app RED tests reproduce corruption/stale codec overwrite; original UI source/exe/logs are immutable under `/tmp/rustpy-workspace-callers-red*`. Checked settings service is clean `d1f3caf0189119b79946ca1fd6c01a0f47a100ef` at `/tmp/rustpy-workspace-store`: independent source and **73 actual tests** accepted, `/tmp/rustpy-workspace-store-independent/`; exact 8 MiB limit and oversize refusal included. Windows GNU all-target typecheck also passed, `/tmp/rustpy-workspace-store-windows-check.metadata.json`, without a Windows runtime claim. Legacy whole-replacement wrapper cannot infer stale intent; production clients must use retained snapshots and narrow patches. No parent-directory crash-durability claim.
- Caller author **foundation_project** works in `/tmp/rustpy-workspace-callers` with accepted backend dependency cherries `124dedf`/`393496d`, own UI/project-loader/CLI-exclusion files. Candidate checks pass; first focused pipeline **58675 terminal101**: UI9, project55 and CLI94 passed; Clippy found a new-widget possible_missing_else lint. Original failure remains preserved. Actual dirty-notebook/clean-Document exit regression **83665 terminal101**, zero passed / one failed; original source/log/immutable exe pinned under `/tmp/rustpy-workspace-notebook-red-*`. Author is repairing the two complete-tab exit predicates and the review blockers before a new freeze. Independent live review found derived pending edits survive reversion, partial acknowledgments can reset other conflict baselines, and refused Discard transitions can permanently disable persistence; these source repairs are now reviewed as substantively present, along with legacy BP/set-order/watches normalization and complete-tab notebook exit guards. Fresh caller full UI **16678 terminal101** had 694 passed / two failed / one ignored: legacy startup-terminal fixture saved a whole workspace after lease acquisition; new failed-switch competitor-lease assertion failed without proving initial ownership. Exact failed runtime/source copies/logs remain `/tmp/rustpy-workspace-callers-full16678/` (source reconstruction caveat recorded after two fixture-only edits). Fixture ordering and additive initial lease/error/object/dev/inode diagnostics preserve old assertions; fresh full UI/project/CLI gate **31181** is live/frozen. Original lease-failure cause remains unproven; do not label it timing or change production based on speculation. After that gate is terminal, caller still needs startup-task reversion pruning and recovered codec-map synchronization that retains pending additions/deletions, each with actual regressions and new clean gates/review. Reviewers **plugins** (transitions/setup) and **foundation_boundaries** (domains/loaders) found these issues; their live source is NOT approved. UI author exclusively owns af8-1 target/jobs1. Root insight3 cache is released after publication; settings cache is released after Windows check. Fresh corrupt-workspace candidate native fixtures are prepared at `/tmp/rustpy-workspace-native-green`, no launcher pin/GUI execution yet.
- Separate author **foundation_vfs** implements authenticated per-window registry/IPC at `/tmp/rustpy-window-registry`, owning CLI instance/ipc/registry/module/manifest files; source baseline `00bf55a`, dedicated target/jobs1. Actual RED proves `--new-window` has no endpoint. First focused green found concurrent entry disappearance; independent **foundation_indexes_review** additionally found discoverable-before-lease registration race. Clean registry candidate **`fc6d079`** passed author 109 CLI tests, strict affected Clippy and fmt; creation/disappearance races and abandoned-candidate limit are repaired. Independent original107 replay accepted the race fixes but executed an existing completion fixture redirection to polluted `/dev/null`; that operational caveat is preserved. Test fixture now uses an owned regular sink and fresh independent109 source/runtime review accepted exact `fc6d079`, with all source/exe pins and unfiltered/defaultparallel execution; `/tmp/rustpy-window-registry-final-independent/replay.metadata.json`. Windows GNU CLI all-target typecheck passed exact frozen `fc6d079`, unchanged source hashes and clean HEAD; `/tmp/rustpy-window-registry-windows-check.log` and `windows-pins.json`. No Windows runtime claim. No main merge/native yet. Root owns UI `launch.rs` bridge in isolated `/tmp/rustpy-window-launch-bridge`, including accepted-project registration and request-consumption project check. Actual queued-request RED gate **31661 terminal** had child test exit101, zero passed / one failed: an authenticated request queued before an accepted project switch opened its file in the replacement project. Original source/log/command metadata and immutable UI SHA `410659b363d13ff6ca8c7797d520fdd251dd85eac17ecce9500cb45715f89b37` are preserved at `/tmp/rustpy-window-launch-red-*`. Root repair is clean/frozen `dfea0dd` (launch implementation `33bcc61` plus separate reused caller accessors); fresh gate **65192** is live: focused six and full UI **687 + two i18n tests** passed, one existing ignore; CLI/strict Clippy remain queued or active, root insight3 cache exclusively reserved. Independent launch source review found a required cache repair: published A → accepted B with failed metadata publication → accepted A can skip registration because the cached published project remains A while endpoint truth became B. Source is NOT accepted; after gate65192 is terminal, add this actual regression and clear the cached registration on error before a fresh full gate/review. Fresh two-window Xvfb fixtures/coordinator are prepared under `/tmp/rustpy-workspace-two-window-native` but require a new accepted connected launcher pin before any GUI runs. Accepted settings service remains immutable; Typed editor-layout/session schema is independently source/runtime accepted at clean `4fe2d1b` in `/tmp/rustpy-editor-session-schema`: all 83 settings tests, source/exe pre/post pins, `/tmp/rustpy-editor-session-schema-independent/metadata.json`. Do not merge its schema alone before the actual UI capture/restore bridge, since older caller session collection would clear known layout. Separate `foundation_indexes` durable WindowSessionStore implementation begins in `/tmp/rustpy-window-session-store` with its own new cache; live registry and recent-project history alone do not restore the previous window cohort. UI `project_open::spawn_new_window` must use corrected detached stdio before native multiple windows. Split/group/per-group-active/ratio/detached session persistence and reopening/focusing project windows remain future connected work; do not complete roadmap session/multiple-window rows from a service alone.
- **Model policy: GPT-6.1-sol only.** The user's explicit correction overrides the original attachment's Opus instruction. No Claude/Opus agent use or nested delegation. Keep about six active agents including root, disjoint author files and sequential merges; all GUI only byte-identical `scripts/smoke.sh` under Xvfb. CLI/test tool invocations use actual closed stdin pipes and remove DISPLAY/WAYLAND; never knowingly inspect/change the polluted regular `/dev/null`.



The entries below retain earlier evidence; current publication and gate status are in the bullets above.

- **Whole Save is merged into main as `e24b217`** from exact independently accepted `5ea3dcb14b4450a38e0885782471d3e42fb8af1e`. Isolated gate85575 terminal0: strict workspace all-target Clippy, **2,756 full tests / zero failed / 17 ignored / 125 targets**, actual launcher build, stdio7. Independent immutable UI replay **678 + two integration tests**, one existing ignored, source/bin pins; all 21 new Save/notebook guard cases passed. Root **four scoped native behaviors plus two fresh visible-error repeats**, independent **four native cases**, all captures viewed/exactbytes verified and every GUI handle closed; `/tmp/rustpy-save-native/outcomes.json`, `/tmp/rustpy-save-native-independent/outcomes.json`. Root late-write fixtures restore only their own readonly permissions after verifying actual provider execution. Roadmap **80 complete / 209 partial / two blank**, both new Save findings FIXED; broader related rows remain partial. Publication requires fresh exact-main Clippy/full tests/actual build/stdio before push. Main gate script `/tmp/rustpy-save-main-gate.py` and future evidence `/tmp/rustpy-save-main-evidence.json`; root insight3 exclusive. Main/source freezes after this documentation commit until the gate is terminal. `origin/main` remains published encoding `aa54373` until verified push.
- CI preparation remains isolated `/tmp/rustpy-strict-ci-format`, source-reviewed helper `95d6c8a` plus sequential accepted Save-fixture merge `073b755`. Root workflow makes fmt strict/locks checks/explicit launcher; lexical helper with five tests replaces layout-dependent coverage parsing without changing old assertions. Whole-workspace mechanical formatting, literal/fixture preservation and runtime validation remain next; no CI main merge yet. New foundation session/persistence gaps are source audits, requiring reproduced tests and bounded later batches; the full 291-row goal remains active. GPT-6.1-sol only, no Claude/Opus.

- **Published encoding main `aa54373ca9199de588e0a7691e52cda0c77cf192` is verified on `origin/main`.** Gate **96471 is terminal, exit 0**: strict workspace all-target Clippy, **2,712 full tests, zero failed, 17 ignored across 122 targets**, actual launcher build and seven stdio checks. `/tmp/rustpy-encoding-main-evidence.json` includes exact source, commands, logs, counted totals and verified remote SHA. Main binary SHA `6047ac573a50f576622993c66c0d586851fb7686af562b5d33c3c2d3fd4b7f50`; all production files are identical to the independently accepted/native-proven isolated encoding source `1a5d6c0` (only docs/merge ancestry differ). Goal remains active: **79 complete / 210 partial / two blank**. Root insight3 cache released after all handles closed.
- Whole-Save batch is now clean/frozen at **`5ea3dcb14b4450a38e0885782471d3e42fb8af1e`** in `/tmp/rustpy-save-transaction-ui` (`foundation/save-transaction-ui`). Sequential formatter merge follows source/runtime acceptance of `af2e1be` (**252 passed, no failures/ignores/filters**, `/tmp/rustpy-save-format-independent-tests.log`); accepted text `d06acbb1` (**124 passed**) and settings `bceecc15` (**54 passed**) are already integrated. All agents use **GPT-6.1-sol**, overriding the attachment's Opus instruction; at most six active including root, no children. Formatter Unix ownership now reserves leader identity through group cleanup; Windows cross-compilation passed, Windows runtime was not tested and finite cleanup failure remains explicitly bounded.
- Actual Save prepares notebook serialization, formatting, immutable candidate import analysis, whitespace/newline and codec/EOL bytes before checked write; only successful write publishes Document/history/editor/markers/codec/Local History. New default-true caret-line whitespace setting is implemented. Actual manual Reformat shares the same candidate formatter. UI pipeline and additive precedence/breakpoint/notebook fixtures frozen `2c85726`; root close/window/preview/SaveAll notebook guards and two tests `d547081`; project switch/create/external-sync guards and three tests `2557b51`. External synchronization no longer publishes a pending notebook model before conflict handling. Independent final connected-source review is running. Existing assertions remain unchanged.
- Root isolated union gate **23982 is TERMINAL 101** on exact frozen `c6798c9`, exclusive `/tmp/rustpy-insight3-fix/target`: strict workspace all-target Clippy, **full workspace tests**, actual `cargo build --locked -p rustpy --bin rustpy`, seven stdio checks, real closed stdin PIPE and DISPLAY/WAYLAND removed. Script `/tmp/rustpy-save-union-gate.py`; logs `/tmp/rustpy-save-union-{clippy,tests,build,stdio,encoded-stdio}.log`; terminal evidence will be `/tmp/rustpy-save-union-evidence.json`. Initial gate **44633 ended 101** on a root-authored new test calling nonexistent `execute_action`; preserved `/tmp/rustpy-save-union-initial-setup-clippy.log` and `initial-setup-evidence.json`. Repair `c6798c9` calls actual `handle_action` with default egui context; all assertions unchanged, follow-up independent review requested. Strict workspace all-target Clippy passed; full suite **2,754 passed / two failed / 17 ignored / 125 targets**. Both NEW fixture setup defects independently confirmed: matrix substring `find("changed=")` matches inside `unchanged=` (not a Caret argument-order defect); Markdown inherits final-newline=true while whitespace-only expected bytes omit LF. Root retained `/tmp/rustpy-save-union-first-runtime-{clippy.log,tests.log,evidence.json}` and exact RED UI executables/pins `/tmp/rustpy-save-first-runtime-ui-independent`. Fixture-only repair `5ea3dcb` is independently accepted, expected bytes unchanged, with explicit actual head/anchor row assertions. No production repair was needed. Fresh full gate **85575 TERMINAL 0** on clean `5ea3dcb`: strict workspace Clippy, **2,756 passed / zero failed / 17 ignored / 125 targets**, actual launcher build and stdio7. Manifest `/tmp/rustpy-save-union-evidence.json`; NEW actual binary SHA **`c13fca528149088915d0b4ee7e391142a21863a16bb77c8ee271683fcef08730`**. Independent exact executable replay accepted **678 UI + two integration tests**, one existing ignored, all 21 new Save/guard cases passed with source/binary pins; `/tmp/rustpy-save-ui-independent/replay.metadata.json`. Root and foundation_vfs fresh isolated Xvfb acceptance is now RUNNING using only byte-identical smoke harnesses; no native outcome or main merge is claimed yet. Historical launcher SHA `6047ac…` is the old accepted encoding binary and is invalid for Save native checks; use the terminal fresh gate pin recorded here. Root `/tmp/rustpy-save-native` and independent `/tmp/rustpy-save-native-independent` have fresh fixtures and byte-identical smoke harnesses, root actual Settings captures have begun on the new pinned launcher; independent cases are authorized with the same pin and their own fresh configs. No Save roadmap completion or main merge/push is claimed. Main remains published encoding `aa54373`, with docs-only checkpoints; roadmap **79 complete / 210 partial / two blank**, goal active.


- Independent next-foundation audits are complete: CI masks `cargo fmt --all -- --check` with `|| true`, and two UI action-coverage test helpers parse match arms line by line, losing alternatives when rustfmt wraps them. Source-only CI preparation is isolated at `/tmp/rustpy-strict-ci-format` (`foundation/strict-ci-format`), based on frozen Save `c6798c9`: root workflow commit `67aa6eb` makes fmt strict, locks checks and explicitly builds the actual launcher. foundation_boundaries owns only menu/run-action test helper repair and new test-support helper; no builds/mechanical fmt/GUI yet, no shared Save source mutations. Root separately ran CHECK-ONLY `cargo fmt --all -- --check` on clean Save `c6798c9`: expected exit 1, **436 actual diff paths**, `/tmp/rustpy-strict-ci-format-baseline.{log,json}`; source head/cleanliness stayed identical. CI helper preparation `95d6c8af41657b8fe35bee04eae2366bd0323f02` is clean and independently source-approved (five new lexical fixtures, existing assertions preserved), no compilation yet. Mechanical whole-workspace formatting must wait for Save acceptance and source freeze; then literal/fixture semantics, strict fmt/Clippy/full tests/smoke and independent review precede merge. Next later session gaps: workspace silent malformed-load defaults/direct writes, unpersisted editor split/group layout, and no live project-window registry/routing. Audit metadata `/tmp/rustpy-save-next-foundation-audit.json`. Wider Settings/Reformat/External/Imports/EditorConfig/Actions-on-Save rows remain partial; only the foundation whitespace/final-newline row is conditionally eligible from this Save batch.

- Independently verified encoding batch is merged as **`a8fa6ef`** from frozen `1a5d6c0dc5cee5b88c2b3f34ef883fba19e990d6`. Gate **18619 is terminal, exit 0**: workspace all-target Clippy, **825 affected tests, zero failed, one ignored across twelve targets**, actual `rustpy` launcher build and seven stdio checks. Manifest `/tmp/rustpy-encoding-baseline-evidence.json`; binary SHA `aae27b17137ce02c11cf349489e8a099cb081d99ba0cf74e1cef47b66dca8726`. Independent renewed actual UI snapshots passed **657 unit + two integration tests**, one existing ignored; `/tmp/rustpy-encoding-baseline-ui-review/independent.metadata.json`. This historical merge checkpoint is now published with the final full gate recorded above. All agents use **GPT-6.1-sol**, overriding the attachment's Opus instruction; at most six active including root, no children.
- Fresh actual native Convert→Undo→Save failed before the bounded baseline-codec repair: `/tmp/rustpy-encoding-native/dirty-python-undo.png` and RED `/tmp/rustpy-encoding-undo-save-red.log` are preserved. Two additive regressions `d06b63d` and source-reviewed production `1a5d6c0` use the last written/selected disk codec for the verified baseline while preserving unknown-key visibility. Final fresh root Python case `/tmp/rustpy-encoding-native/root-fixed-results.json` and independent generic Latin1 case `/tmp/rustpy-encoding-native-independent/convert-undo-outcomes.json` both pass exact bytes, CRLF, current dirty Unicode, preserved unchanged trailing spaces, persisted actual codec and clean tab. All screenshots viewed and GUI handles closed; source/bin before/after pins matched. Foundation encoding and §1.6 widgets are complete: **79 done / 210 partial / two blank**. Entire Save atomicity and caret-line whitespace toggle remain next partial batch.
- Prior repaired gate **36516 is terminal, exit 0**, genuinely proving workspace Clippy and **823 affected tests, zero failed, one ignored across twelve targets** at `eaaa12b`. Root caught a build-target mistake: its `rustpy-cli` command built the CLI library and left historical launcher SHA `594ec3…` unchanged. That gate's stdio and original widget run are **excluded from encoding runtime acceptance**, preserved in `/tmp/rustpy-encoding-repaired-pre-launcher-correction.json` and `widget-excluded-old-binary.*`. Correct actual-launcher gate **41334 is terminal, exit 0**, with seven stdio checks and new binary SHA `dbe166159563566159f158e27a0b319fcffc7d0be269709be7fd65d2e76cdf19`; `/tmp/rustpy-encoding-launcher-evidence.json` is authoritative for that source. Failed earlier **79173**, unchanged reused-project fixture failure, and production-only session-persistence repair `eaaa12b` remain recorded in `/tmp/rustpy-encoding-union-evidence.json`; no assertion was weakened.
- Independent backend acceptance: settings **52/52**, codec **103/103**, Document **114/114**, and actual immutable UI executable replay **655 passed, zero failed, one ignored plus two integration tests**, all source/binary pins checked with closed stdin pipes and correct package cwd. Evidence `/tmp/rustpy-encoding-persistence-independent-tests.log`, `/tmp/rustpy-codecs-independent-tests.log`, `/tmp/rustpy-encoding-document-independent.metadata.json`, `/tmp/rustpy-encoding-ui-review/independent.metadata.json`. Fresh dbe166 Xvfb root widget/current-dirty Python Convert and BOMless UTF16LE Convert passed exact bytes and viewed screenshots; independent three Reload cases (Latin1 reopen persistence, dirty Cancel/Undo, BOMless UTF16LE) passed unchanged disk bytes and viewed captures in `/tmp/rustpy-encoding-native-independent/outcomes.json`. The initial unfocused independent Undo is excluded; corrected editor-focused proof passed. Final ordinary Save defect acceptance is recorded above.
- Published main `aa3d6b635bc7fbbba5f936b17fc1aa78ec04e7bc` is verified on `origin/main`: exact-source workspace all-target Clippy, **2,664 tests, zero failed, 17 ignored across 120 targets**, actual build and seven stdio checks passed. Evidence `/tmp/rustpy-foundation-final-push-evidence.json`. Main has documentation-only checkpoints afterward; roadmap is now **79 done / 210 partial / 2 blank**, goal active. Independent scope review and final repaired native acceptance support the two encoding rows; neighboring project separator and entire Save atomicity rows remain partial.
- Prior read-only audits identified full Save atomicity and the missing caret-line trailing-space toggle; active isolated implementation and accepted dependencies are recorded above. A prepared Save must include notebook serialization, optional formatting/import optimization, whitespace/final-newline and output-format validation before checked write, publish staged edits/full format/carets/markers only on success, and record one coherent history unit. Legacy optional formatter/import paths currently mutate before encoding/write failures, so the bounded prior preflight fix is not whole-save atomicity. Settings require a backward-compatible default-true `keep_trailing_spaces_on_caret_line`, with independent EditorConfig strip/newline precedence and Markdown/Python string safeguards. Preserve selection-only built-in formatting, active-tab format-on-save, dirty-only SaveAll (include dirty notebook model), external formatter trust/process ownership, nested transaction rollback dirty identity, and immutable semantic candidate analysis. Assign non-overlapping Save pipeline, text format-history, formatter/candidate-snapshot and settings UI authors after encoding integration; at most about six agents including root, GPT-6.1-sol only.

- Latest integration includes accepted Document markers `1ae0c2e`, generated-cache event ownership `8b0978c` and shared Document/LSP/DAP positions `781e907`. Roadmap is **77 done / 212 partial / 2 blank**; both marker and UTF-16 foundation rows are complete. This documentation checkpoint receives a fresh exact-HEAD workspace Clippy/full-test/build/stdio gate before publication; `/tmp/rustpy-foundation-final-push-evidence.json` and `origin/main` are authoritative for final publication. The larger roadmap remains incomplete.
- Cache-fixed main `c4f9000` gate `94185` passed workspace all-target Clippy, **2,656 full tests, zero failed, 17 ignored across 120 targets**, build and four stdio checks. Evidence `/tmp/rustpy-cache-fixed-main-evidence.json`; binary SHA256 `178996b609d4031b7c03b1484dd18fd717a6d0d6a2822d1984fc6eea0cd5ece5`. This replaces the earlier failed gate as current runtime evidence without discarding its failure log.
- Shared final union `3a355c6` gate `17113` passed workspace Clippy, **833 affected tests, zero failed, one ignored across twelve targets**, build, four stdio checks and real UTF-8/16/32 incremental diagnostics/completion/semantic-token probes. Evidence `/tmp/rustpy-position-cache-union-evidence.json`; binary SHA256 `594ec3c9fc643d25ba774d910a0ece69f4de2e2e05070a30a20c58690a078858`. Independent final exact-binary protocol acceptance is `/tmp/rustpy-shared-position-final-independent-{stdout.log,stderr.log,metadata.json}`; prior exact-binary 41/41 installed-debugpy tests remain accepted because DAP code is unchanged. Root inspected fresh `/tmp/rustpy-position-native/` captures and outcomes: joined-mark properties restored, actual ZeroDivisionError frame caret lands on slash after π😀 at scalar column25 (byte29, UTF-16unit26), exact bytes preserved. A delay20 run timed out without a screenshot, and another fixture stopped at an inherited legacy breakpoint; both are explicitly excluded from exception proof. Corrected fresh fixture clears both breakpoint representations and uses delay18. All GUI handles closed.
- Historical published checkpoint `d59d5e5` passed its gate. Exact-HEAD publication gate `79911` passed workspace all-target Clippy, full tests **2,590 passed, zero failed, 17 ignored across 118 targets**, desktop build and four stdio checks. Manifest `/tmp/rustpy-foundation-current-push-evidence.json`; binary SHA256 `d221ba82aca3ab7d496f85b668f83f4e0b96363584426bb844147b9f0408a382`.
- Final marker main gate `98667` is terminal, exit 101 on exact source `8115a50`: workspace all-target Clippy passed; full tests had **2,651 passed, one failed, 17 ignored across 120 targets**. The sole unchanged LSP type-definition test was rejected as ContentModified. Source-backed diagnosis: lazy materialization of bundled stubs inside a watched workspace can treat the application's own generated-cache event as a source change. Forty-three standalone repetitions passed, so no deterministic reproduction of the timing-dependent original failure is claimed. Logs `/tmp/rustpy-marker-main-{clippy,tests}.log` are preserved; build/stdio did not run after the failed suite. Repair `b237c1c` is independently reviewed and merged as `8b0978c`: only configured application-owned cache events are excluded, while real project/user-stub changes still invalidate snapshots and Created events refresh inventory. Corrected deterministic runtime RED failed before production; final 60 LSP tests and strict Clippy passed, all 56 originals unchanged. Initial independent runs used the polluted regular /dev/null despite claiming a closed pipe; exclude that operational claim; the corrected actual closed-pipe run passed all 60 tests with unchanged source/binary pins. Full stdout/stderr and command metadata are under `/tmp/foundation-lsp-cache-review/independent-closed-pipe.*`. No new push until fresh full gates pass.
- Independently accepted Document markers and all four editor clients are merged as `1ae0c2e`. Connected candidate `c63ca84` passed gate `89489`: workspace all-target Clippy, **725 text/UI tests, zero failed, one ignored across eight targets**, desktop build and four stdio checks. Manifest `/tmp/rustpy-marker-line-repaired-evidence.json`; binary SHA256 `b0434187c45efe5c0a62df324e44d5e7f565b28e3e6e274085cea10fad499cd9`. Final combined main gates are required before another push. Roadmap is **76 done / 213 partial / 2 blank**.
- The real joined-line marker defect is fixed. Causal baseline `24390` compiled and failed both actual adapter regressions; its log remains `/tmp/rustpy-markers-joined-line-before-runtime-fixed.log`. Eager original-line ownership now survives join/rename, cumulative edits, Undo/Redo and explicit rollback. Fifteen new backend tests passed alongside all 66 unchanged originals; twenty actual app tests and eleven fold tests passed. Hidden joined owners retain distinct properties; explicit published-row removal retires all owners. Nonempty replacements retain the first replacement row; separate whole-line deletion plus insertion creates a new owner. Original point/range policies are unchanged. Initial union gate `94772` failed compilation solely because two new test scopes lacked Result unwrapping; setup-only repair `c63ca84` leaves every production line and assertion intact.
- Root inspected four fresh Xvfb captures proving exact saved Unicode/formatting bytes, join/Undo restoration of both breakpoint/bookmark property sets, sticky highlights and raw-docstring folding. Independent review inspected five more fresh captures proving split-document highlight isolation, active-only Escape clearing and collapsed fold movement/Undo without hidden-caret reveal. Evidence `/tmp/rustpy-marker-line-native/outcomes.json` and `/tmp/rustpy-marker-union-client-review/outcomes.json`. All actual scripts finished and GUI handles closed. Teardown BadWindow messages and an excluded harness-start race are preserved.
- Historical shared-position starting source `7bb6fc7` in `/tmp/rustpy-text-positions`: Document indexed byte/scalar/UTF-16 APIs, raw immutable physical-line TextIndex and actual LSP/DAP delegation. Three authors owned disjoint files; independent source review passed, backend 55/55 tests and strict Clippy passed. Marker main is integrated in clean union `e1e00d2`; gate `14444` passed workspace Clippy, 829 affected tests (zero failed, one ignored), build, four tracked stdio checks and actual Unicode UTF-8/16/32 incremental diagnostic/completion/token probes. Independent exact-binary stdio and 41 actual installed-debugpy tests passed without skips; evidence `/tmp/rustpy-position-union-evidence.json` and `/tmp/rustpy-shared-position-independent-{stdio,debug}.log`. Both the snapshot-cache repair and shared-position source are now integrated and accepted as recorded above. Encoding Convert/Reload, Python-cookie path policy, explicit caret-line whitespace setting and strict CI formatting remain separate gaps.
- Idle generated `/tmp/rustpy-rendered-docs/target` was retired after a fresh `/proc` scan showed zero readers/builders; source and evidence remain. Active caches were untouched, leaving approximately 118 GiB free. Every Cargo invocation uses an actual closed stdin pipe; never use or modify the polluted regular `/dev/null`.

- Usages clients are merged as `63af05e` after independent source/actual UI/LSP acceptance. Root gate `56829` passed workspace Clippy, full tests **2,584 passed, zero failed, 17 ignored across 118 targets**, build and four stdio checks. Manifest `/tmp/rustpy-usages-integrated-evidence.json`; native/stdio evidence `/tmp/rustpy-usages-client-review/outcomes.json`. Root inspected background usages and caller screenshots. One reviewer wrong `--lsp` invocation briefly launched outside Xvfb, was stopped and explicitly excluded; corrected stdio strips display variables and every accepted GUI run used the tracked harness.
- Raw REPL physical-line mapping `1a06b75` (40/40 independent actual debugger tests) and save-policy preflight `632e254` (663 author tests, 611 independent UI tests, actual failed-save/Undo Xvfb) are sequentially integrated. Save native generator initially used invalid `CtrlEnd`; those captures are excluded. Corrected `End ctrl` captures were independently inspected by root; exact Latin-1 bytes, CRLF and absent final newline remained intact. A direct compiled UI run initially used project-root cwd and triggered startup trust dialog in six unrelated tests; the full default-parallelism rerun used Cargo’s package cwd and a real closed stdin pipe and passed. Prior optional formatter/import save actions remain separate behavior. Both fresh backlog findings are fixed within their stated scopes; final combined gates precede another push.
- Historical marker checkpoint (superseded by the accepted batch above) **`4f591c3`** was independently source-approved: core remains exact `cc59f22`, adapter SHA256 `ce98c409e2d01c312c758ede1d1598bc5358f7e7f30107dd3de40569cbd9c3f3`, 16 actual adapter/formatter tests plus 11 fold tests. Initial gate `57074` closed 101 at compilation due to two missed extraction-highlight callers; root connected both without altering assertions. Repaired gate **`9607` closed successfully**, including workspace Clippy, text/UI tests/build/stdio. Logs `/tmp/rustpy-markers-clients-repaired-{clippy,tests,build,stdio}.log`; failed first Clippy log preserved. Historical Xvfb fixtures `/tmp/rustpy-marker-native/` ran; fresh accepted replacement evidence is listed above. No marker completion or merge is inferred.

- Main checkpoint **`d8d77c2` is pushed**. Exact-HEAD gate `99001` passed workspace all-target Clippy, full tests (2,580 passed, zero failed, 17 ignored across 118 targets), build and four stdio checks; binary SHA256 unchanged `47283a15bd3d9b2599cb536a5e33f40151ec8808280b481cfad2f8052c556c81`. Evidence `/tmp/rustpy-main-debug-push-evidence.json`. Usages union gate `75597` closed successfully: 1,051 affected tests, zero failed, two ignored, workspace Clippy/build/stdio; fresh actual UI/LSP acceptance is running on binary SHA256 `2fa3f8de52d414f10db92bb7f7a982f0ea7a6ff7dbb3a6d39d9dead8163d6d3a`.
- Fresh foundation audits found two concrete defects: failed encoding validation can occur after save cleanup has already mutated text/format, and raw REPL lone-CR input is mapped as one line by DAP completion helpers while debugpy splits physical lines. Bounded isolated repairs are assigned below; both roadmap rows remain partial. Save preflight author foundation_project owns save_ui/tests in `/tmp/rustpy-analysis-service-owner` (`fix/save-policy-preflight`, af8-4 cache); completion-newline author foundation_vfs_review owns debug model/completion tests in `/tmp/rustpy-debug-port-fix` (`fix/debug-completion-newlines`, insight3 cache). Marker app/editor source remains isolated and independent. Encoding conversion/reload UI, Python-cookie path policy and explicit caret-line whitespace setting remain separate gaps.

- Integrated debugger fixture repair `4155108` (author `52421dd`) passed root gate `71599`: workspace all-target Clippy with denied warnings, full tests **2,580 passed, zero failed, 17 ignored across 118 targets**, desktop build and four tracked stdio checks. Independent exact-binary review passed 38/38 debugger tests with all 32 originals unchanged and four real concurrent debugpy sessions. Binary SHA256 `47283a15bd3d9b2599cb536a5e33f40151ec8808280b481cfad2f8052c556c81`; evidence `/tmp/rustpy-main-4155108-evidence.json`. The prior root gate `66666` is terminal, exit 101: Clippy passed; tests had 2,579 passed, one failed, 17 ignored. Its sole new allocator fixture assumed an OS port stayed free after release; the test-only repair holds a real socket clone and retains exact logical lease assertions. Failed logs remain `/tmp/rustpy-foundation-current-main-{clippy,tests}.log`.
- Usages client gate `11733` is terminal, exit 101: Clippy passed; affected tests had 1,049 passed, two failed, two ignored across 16 targets. Only two existing UI debugger hover tests failed on its older debugger source. Fresh independently approved union `46955e2` preserves all usages files and integrates current main’s reviewed debugger repair; renewed gate `75597` is live, with logs `/tmp/rustpy-usages-debug-union-{clippy,tests,build,stdio}.log`. Marker folding source has 11 reviewed regressions; actual breakpoint/bookmark/highlight adapters and formatter preservation are in progress in the isolated marker branch, with root owning client wiring and plugins independent review. No marker completion is claimed.

- Debug port repair `b7fae074` is now integrated after independent source/runtime approval. Same-process sessions retain a unique logical listen-port lease until transport/child teardown and Drop. Strict affected Clippy and 38/38 author/independent tests passed, including all 32 byte-identical originals and four real concurrent debugpy sessions with distinct ports/PIDs, correct markers and source frames. Independent test binary SHA256 `7ae394ea1fb0f56c90678306702ae8afc860756cd1e28003e704129dcfd80246`. The new backlog finding is marked fixed for same-process ownership, with external bind-handoff scope explicitly retained. Final combined main gates are next; no new push is inferred. The failed allocator fixture assumed released OS ports stayed available; corrected fixture tests 128 real listener clones at one still-bound logically leased address without weakening the exact exhaustion assertions.
- Marker backend `cc59f22` is clean, source-approved by plugins and passed 66 real text tests plus strict text all-target Clippy. Its four files remain isolated pending root's actual UI clients and native checks. Exact evidence/API guidance: `/tmp/rustpy-markers-handoff.md`. Usages client union `2c2160e` is independently source-approved; gate `11733` passed workspace Clippy and remains live for affected tests/build/stdio. Do not restart its quiet compile.
- Reviewed shared diagnostic composition/clients are merged as `998b17f` after independent source/runtime approval, successful union build and four stdio checks (`42508`), and fresh root Xvfb Save-word disk/source-byte assertions on union binary SHA256 `396e06f2b4ed24fc2e8f3b0f6748d35ade00ac24e6666189649da0e99746d32e`. Root inspected `/tmp/rustpy-analysis-service-union-native/saved-word.png`; evidence manifest `outcomes.json` explicitly retains the failed full debugger gate. Main service files match accepted `f67e681` and startup files match `d4d8b7f`; `/tmp/rustpy-service-main-union.json` records this scope. Whole layout stays partial; no push until fresh full combined gates pass.
- Usages backend `5404a3c` passed independent source approval, 377 independently executed tests (one ignored), and exact replay of both 45-line parity probes. Author affected gates passed 379 tests, Clippy and build. Root integrated current main into isolated usages, resolving lock union to retain regex plus search, then connected all seven actual UI/LSP operation calls across five files at `2c2160e`. Root gate `11733` is live against this frozen client union, using exclusively `/root/rustpy/target`; independent client/union source review is underway. Source remains isolated until actual client gates and native Find/Show Usages, Rename and Call Hierarchy acceptance.
- Shared diagnostic union gate `47772` is terminal, exit 101: workspace Clippy passed; full tests had 2,568 passed, one failed, 17 ignored across 118 targets. The only failure was the existing debug exception-column integration test: `Failed("Server[pid=1507429] is already being debugged.")`. Its assertion is unchanged. The released temporary-port/child-bind race is a concrete suspected cause under concurrent sessions; diagnose and fix real launch ownership, not by serializing or weakening tests. Failed log `/tmp/rustpy-analysis-service-union-tests.log` is retained. Root continuation `42508` separately builds the union and runs tracked stdio; do not claim the failed full gate passed. `/tmp/rustpy-debug-port-fix` is a separate bounded repair: foundation_project author, foundation_indexes independent reviewer, only debug launcher/client/tests, dedicated insight3 cache; no overlapping service/usage/marker source ownership. Main remains unpublished after startup merge until a fresh full combined gate passes.
- Published checkpoint `f22119c` passed exact-HEAD gate `33123`: all-target workspace Clippy, full tests (2,555 passed, zero failed, 17 ignored; 118 targets), build and four stdio checks. It is pushed to origin/main. Evidence manifest: `/tmp/rustpy-foundation-push-evidence.json`.
- Startup interpreter/terminal repair `d4d8b7f` is independently approved and merged as `75600c9`. Author workspace Clippy, 661 project/UI tests (zero failures, one ignored), build and three Xvfb cases passed. Independent eight focused tests and five fresh Xvfb cases verified a saved external symlink interpreter on actual Run, correct first/startup/restored Terminal environment with one tab, activation disabled, and untrusted provider nonexecution through actual Preview Safe Mode. Evidence: `/tmp/rustpy-startup-independent/outcomes.json`; binary SHA256 `3f884db09ad2e8e1a0bf1e921189c22a12ad1a0f89cc79fc574acb590d097f8b`. The ambient-working-directory fixture defect was repaired before final gates. Failed probe gate `22177` encountered polluted inherited stdin and is preserved separately; later gates passed. Integrated main after this merge still needs fresh combined gates before another push.
- Shared diagnostics `b3688c8` passed independent actual CLI/LSP/native acceptance: exact Unicode regex ranges, dictionary/suppression/stub policies, actual request cancellation and Save-word disk effects. Root inspected native screenshots. Evidence: `/tmp/foundation-service-review/evidence.md`. Current-main union `f67e681` is clean and independently source-approved; root full workspace gate `47772` ended with the unrelated debugger failure recorded above. Continuation `42508` handles build/stdio; final combined gates remain required. This branch is not yet merged.
- New bounded ownership batches: `/tmp/rustpy-usages-owner` (foundation_indexes_review author, foundation_vfs independent reviewer) moves actual project scanning/caller collection to search with acyclic semantic facts; root owns eventual UI/LSP bridges. `/tmp/rustpy-document-markers` (foundation_boundaries author, plugins independent reviewer) adds Document-owned markers with explicit affinities/deletion policies, identity guards and nested transaction metadata rollback; root owns eventual breakpoint/bookmark/highlight/fold clients. Both remain partial and unmerged. Existing caches are separately leased: usages `/root/rustpy/target`, markers af8-1, shared diagnostics af8-4. No overlapping cache writes or nested delegation.
- Latest verified integrated source: `2dd3c9c`, clean before this documentation update. Root gate `19650` closed successfully: workspace all-target Clippy with denied warnings, full workspace tests (2,555 passed, zero failed, 17 ignored; 118 targets), desktop build and all four tracked stdio regressions. Logs: `/tmp/rustpy-foundation-batch-repaired-{clippy,tests,build,stdio}.log`. The prior missing-input EOF failure is repaired; its failed gate remains recorded below. Combined binary SHA256 `ce6cf01bdc0a448fc507db687fd1be2c1e93b074077953ef0bd9e83fc1bb2832` passed fresh byte-identical-harness Xvfb checks: an older retained Unicode branch restored exactly, and one Undo after actual Code Cleanup restored exact original bytes. Root inspected both screenshots and compiled both saved Python files. Evidence: `/tmp/rustpy-foundation-batch-main-native/{branch-restored,cleanup-restored}.png`. Edit transactions and Undo/redo tree are now `[x]`, supported by independent source/native review and 5,000-operation stress. Full session and workspace-layout rows remain partial.
- Isolated shared diagnostic clients `b3688c8` passed root gate `91627` (closed exit zero): workspace all-target Clippy, 875 affected tests, zero failures, two ignored, build and four stdio checks. Logs: `/tmp/rustpy-analysis-service-ui-{clippy,tests,build,stdio}.log`; binary SHA256 `ffb5a3333590885f1edb5e471b166474440691822fe7db59f6dcb51bc58afcd2`. Independent connected-source approval is complete; fresh actual CLI/LSP/UI acceptance is assigned to foundation_indexes. This branch still needs current-main union and renewed gates before sequential merge. Startup interpreter/first-terminal repairs are isolated in `/tmp/rustpy-project-startup-fix`; foundation_project owns author validation and foundation_vfs_review independent review. No acceptance is inferred while their gates are live.
- Work resumed with **gpt-6.1-sol** subagents, as corrected by the user; the older
  Opus instruction is superseded. Plugins backlog fixes were independently
  reviewed and merged as `6f39a3a` (author commit `0ba08d2`); all six findings
  are resolved with regressions and Xvfb checks. Run/test was independently reviewed
  by root and merged as `1a32534` (author `4bf1862`); networking/secrets was
  independently reviewed and merged as `c9595a1` (author `7ae066f`). Index author
  `ef469b2` has independent signoff and final-binary Xvfb acceptance and is now
  merged. All four paused branches are integrated; combined workspace clippy,
  the full test suite (2,348 passed, zero failed, 17 ignored), and binary build
  passed. Logs are `/tmp/rustpy-four-backlogs-integrated-{clippy,tests,build}.log`.
- Baseline `main` (`dfb900e`): workspace clippy with all targets and denied warnings
  and `cargo test --workspace --no-fail-fast` passed on 2026-10-11;
  logs are `/tmp/rustpy-main-baseline-clippy.log` and
  `/tmp/rustpy-main-baseline-tests.log`.

- The baseline before this batch was `dfb900e`; `origin/main` records the latest
  published checkpoint. Integrated plugins workspace clippy and touched-crate tests passed;
  logs are `/tmp/rustpy-plugins-integrated-clippy.log` and
  `/tmp/rustpy-plugins-integrated-tests.log`. Push only after the gates pass.
- Integrated run/test workspace clippy and touched-crate tests passed (661 passed,
  one ignored); logs are `/tmp/rustpy-runtest-integrated-clippy.log` and
  `/tmp/rustpy-runtest-integrated-tests.log`. Networking integration workspace
  clippy and touched-crate tests also passed; logs are
  `/tmp/rustpy-netsec-integrated-clippy.log` and
  `/tmp/rustpy-netsec-integrated-tests.log`.
- Combined-binary Xvfb import completion accepted and saved the correct import and
  identifier. Warm and fresh-configuration repeats had no freeze/panic messages.
  The initial run reported a 9.2-second Save pause while branch caches were being
  copied; retain that observation when investigating disk-load responsiveness.
  Screenshots/logs are under `/tmp/rustpy-combined-backlogs-smoke/`.
- The resumed independent audit found defects beyond the paused branches.
  Reader folding/library opt-out, formatter range/bytes/CRLF corruption, and
  passive debugger hover/multiline inline scopes are now repaired and reviewed.
  Git serialization and CLI/LSP snapshot/index/launcher repairs are reviewed,
  merged and validated. Distribution/update-check, code-insight3 origin/abstract
  enforcement and zero-width Replace in Files repairs are now independently
  reviewed and merged as `2767842`, `e50e38f` and `9bb6198`. Combined workspace
  Clippy, full tests (2,381 passed, zero failed, 17 ignored), desktop build and
  tracked real-stdio regression passed through `e50e38f`; logs are
  `/tmp/rustpy-reviewed-repairs-integrated-{clippy,tests,build,stdio}.log`.
- Reader rendering and persistent library protection preference are reviewed
  and merged as `486ca1e` (author `8e22478`); integrated clippy and settings/UI
  tests passed (593 passed, one ignored), with Xvfb evidence under
  `/tmp/rustpy-docs-smoke/`. Formatter range/bytes/CRLF repairs are independently
  reviewed and merged as `099f241` (author `c3f380d`); integrated workspace
  clippy and formatter/settings/UI tests passed (653 passed, one ignored).
- Debugger repairs are independently reviewed and merged as `31e69a1` (author
  `18ced60`); integrated clippy and UI/debug tests passed (578 passed, one ignored).
  Git guard author `5607192` passed root review and merged as `abd5975`;
  integrated workspace clippy, VCS/UI tests (618 passed, one ignored), and rebuilt
  combined binary passed (`/tmp/rustpy-git-guard-integrated-*`,
  `/tmp/rustpy-reviewed-backlogs-build.log`).
- CLI/LSP repairs `f9b4ee5` passed independent review and merged as `2709fb1`;
  integrated workspace clippy, CLI/LSP/main/UI tests (667 passed, one ignored),
  binary build and tracked real-stdio fixture passed
  (`/tmp/rustpy-cli-lsp-integrated-*.log`).
- Foundation diagnostics `a7fec73` independently reviewed and merged as
  `02def2a`: continuous log rotation, local panic reports, explicit CLI and
  Help/Find Action exports. Integrated workspace Clippy, CLI/main/UI tests
  (644 passed, zero failed, one ignored), desktop build and real-stdio regression
  passed (`/tmp/rustpy-diagnostics-integrated-{clippy,tests,build,stdio}.log`).
  Native export and independent archive/panic/rotation checks passed. Windows CLI
  cross-check passed, no native Windows/macOS claim. §0.1 logging is now complete.
- Refused-rename save-state repair `7e4e5b7` passed independent exact-hash
  review, 26 text and 557 UI tests, Clippy/build, and clean/dirty/cancel native
  checks; merged as `452e7b9`. Integrated workspace Clippy, text/UI tests
  (585 passed, zero failed, one ignored), rebuilt binary and real-stdio checks
  passed. Root handle `12099` completed successfully.
  Logs: `/tmp/rustpy-rename-restored-integrated-{clippy,tests,build,stdio}.log`.
  Native evidence: `/tmp/rustpy-rename-restored-dirty-smoke/outcomes.md`.
  Root owns documentation and sequential integration. Tabs/focus native QA
  passed 29 bounded probes and run/rename covered 15 cases; evidence is
  `/tmp/rustpy-tabs-focus-qa/evidence.json` and
  `/tmp/rustpy-run-rename-artifacts/outcomes.md`. Find/replace was rechecked
  under `/tmp/rustpy-qa-find-recheck/outcomes.json`; initial loaded Save pauses
  remain recorded, warm serial repeats had no freeze messages. All six original
  debugger/console cases passed on pinned `2709fb1`, with exact per-case evidence
  in `/tmp/rustpy-debugconsole-qa/outcomes.json`. Refreshed combined main also
  passed native prefix replacement (`/tmp/rustpy-reviewed-final-smoke/`). Roadmap
  custom JSON UI themes are independently reviewed and merged as `778c7b7`.
  Follow-ups retain valid colors on invalid reload/Cancel, explain startup fallback,
  and keep Settings buttons visible beside long errors with one full hover tooltip.
  Outline emoji branch `3961931` is independently reviewed and merged as `05b583c`;
  the merge retained the newer reviewed Settings footer. Both bundled and custom
  fonts passed actual glyph/caret/UTF-8 checks. Combined workspace Clippy, full tests
  (2,422 passed, zero failed, 17 ignored), desktop build and real-stdio regression
  passed on `05b583c`. Logs: `/tmp/rustpy-foundations-integrated-*.log`.
  Current-main Xvfb `/tmp/rustpy-foundations-integrated-smoke/export.png` shows teal
  custom chrome, modern emoji and a successful local diagnostic export together.
  The first startup-only run used waits in the wrong units; corrected seconds-based
  input produced the verified export. Author/independent theme and font evidence
  remains under `/tmp/rustpy-custom-theme-qa`, `/tmp/theme-review-footer`, and
  `/tmp/emoji-review-native`. No real-display/native Windows/macOS claim.
  §0.1 batches are active in separate areas: shared VFS/editor/watch/reload/save
  at `.claude/worktrees/backlog-netsec` (`fix/foundation-vfs`); persistent-index
  content validation/invalidation at `/tmp/rustpy-foundation-indexes`; actual
  analysis/refactor crate relocation at `/tmp/rustpy-foundation-boundaries`
  (`foundation/crate-owners`, frozen author `c534bb7`, independent scoped review
  and 483 tests passed; root UI bridges and combined gates pending).
  Preparatory helper move `073a6f4` has root independent signoff and is merged
  as `6a8327f`. All moved helper bodies and before/after outputs are unchanged.
  Integrated workspace Clippy, semantic/CLI/LSP/UI tests (1,050 passed, zero
  failed, 2 ignored), desktop build and real-stdio checks passed. Logs:
  `/tmp/rustpy-boundaries-integrated-{clippy,tests,build,stdio}.log`. VFS owns core, semantic `db.rs` and filesystem UI adapters; crate work
  owns semantic operations/queries, excluding `db.rs`; index work owns persistent
  index and symbol-index UI adapters. Index behavior commit `bfc60f5` and text
  follow-up `fa15830` passed independent exact-binary native review and merged
  as `1c4e63c`. Integrated workspace Clippy, index/UI tests (617 passed, zero
  failed, 2 ignored), build and real-stdio checks passed; logs are
  `/tmp/rustpy-indexes-integrated-{clippy,tests,build,stdio}.log`.
  Root Xvfb `indexes-verified.png` under the combined smoke directory verifies
  an unsaved `RootCacheModel` survives Invalidate Caches and is then saved.
  Earlier scripts used a literal `#`, which the harness strips as a comment;
  those screenshots do not prove dirty-text preservation. Xvfb shutdown emitted
  BadWindow messages; the smoke exited successfully and the saved file was checked.
  VFS author `a7daf46` passed final tests (959 passed, 2 ignored), workspace
  Clippy/build and native same-metadata reload, dirty-save conflict and external
  file checks. Independent review passed 43 focused tests and genuine dirty/
  external Xvfb checks on the pinned binary. Merged as `6690a20`; integrated
  Clippy, tests (1,017 passed, zero failed, 3 ignored), build and stdio passed;
  session `61279` completed successfully. Root same-metadata reload Xvfb passed
  under `/tmp/rustpy-vfs-integrated-smoke/`. These three foundation rows are complete.
  Logs: `/tmp/rustpy-vfs-integrated-{clippy,tests,build,stdio}.log`.
  Actual rename ownership is frozen at `6f66ff5` with 483 tests, Clippy/build
  and exact before/after probe parity passed; independent scoped review passed.
  Project model/configuration/interpreter ownership is frozen at `4b612797`,
  with author and independent 275 tests and author Clippy/build passed.
  Root UI bridges are independently approved: analysis/refactor `0ae2588`
  (28 namespace substitutions) and project `4a8a650` (owner imports/paths only).
  Both isolated branches passed workspace Clippy; UI/service tests and builds
  were started in sessions `69182` and `75173`, respectively. Analysis/refactor
  session `69182` completed successfully (690 tests, zero failures, one ignored;
  build passed). Native acceptance found a real blocker: converting a class at
  offset zero puts `@dataclass` before its new import, producing invalid Python.
  `/tmp/rustpy-crate-ui-smoke/project/person.py` records the actual saved result;
  repaired in independently reviewed `c764b43`, with seven Document edit/undo/redo
  and Python execution fixtures. Final combined gate `95302` passed (1,043 tests,
  zero failures, 2 ignored), workspace Clippy/build/stdio and actual native retry
  passed. The saved conversion parses, compiles and executes in Python; screenshot
  `/tmp/rustpy-crate-ui-smoke/dataclass-fixed.png`. Merged as `033f0af`.
  Project session `75173` completed successfully: 847 tests, zero failures,
  one ignored, workspace Clippy and build passed. Actual Xvfb run consumed a
  legacy saved configuration, explicit interpreter/environment and shared source
  root, printed `PROJECT_OWNER_OK` and exited zero (`/tmp/rustpy-project-ui-smoke/run.png`).
  Project ownership merged as `db8fb27`; integrated Clippy, 862 tests (zero
  failures, one ignored), build and stdio passed; session `81124` closed.
  Current-main Xvfb execution also passed (`integrated-run.png` in that directory).
  Logs:
  `/tmp/rustpy-crate-ui-{clippy,tests,build}.log` and
  `/tmp/rustpy-project-ui-{clippy,tests,build}.log`. Native acceptance remains
  pending final binaries. The rename branch retains its separate app bridge.
  New independent source batches: shared persisted project scope services at
  `/tmp/rustpy-project-scopes` (CLI/LSP currently omit UI-saved root marks), and
  supported PEP 263 encoding-cookie precedence at `/tmp/rustpy-text-encodings`.
  Scope author `35f3491` passed independent 187 tests/source review; root bridge
  `12bc8e4` passed source review and workspace Clippy, 759 tests (zero failures,
  one ignored), build and actual attached-root Go to File navigation. Session
  `46786` closed successfully; native evidence `/tmp/rustpy-project-scopes-ui-smoke/`.
  Scope merged as `14ade44`; attached-root navigation and stdio passed.
  Encoding follow-up `41204bd` corrects CR-only physical line boundaries:
  32 tests/text Clippy and 125 independent Python oracle fixtures passed and
  merged as `ac8db84`. Combined gate `29579` closed successfully: workspace
  Clippy, 2,459 tests (zero failures, 17 ignored), build and stdio passed.
  Logs: `/tmp/rustpy-owners-combined-*.log`.
  Rename candidate `260994e` passed independent integration review, 1,073 tests
  (zero failures, 2 ignored), workspace Clippy/build, stdio and actual Xvfb
  Shift+F6 save of declaration and reference. Merged as `19a5bd9`; native
  evidence: `/tmp/rustpy-rename-owner-native/`.
  Project environment/setup `e726ac3` passed author 614 tests (one ignored),
  Clippy/build and independent backend plus actual wizard/Settings virtualenv
  creation, including completion after closing Settings. Merged as `ced1326`.
  Evidence: `/tmp/rustpy-project-setup-qa/` and `/tmp/project-setup-review-native/`.
  Current integrated source `ced1326` passed workspace all-target Clippy with
  denied warnings, full tests (2,476 passed, zero failed, 17 ignored; 116 targets),
  desktop build and real-stdio regression; session `12345` closed successfully.
  Logs: `/tmp/rustpy-foundation-services-integrated-{clippy,tests,build,stdio}.log`.
  Structural search owner `f06a7d7` passed independent module/test/probe
  review, workspace Clippy, 747 tests (one ignored), build and actual Xvfb
  open/closed-file replacement; merged as `1057062`. Local History owner
  `f686db0` passed byte-for-byte review, Clippy, 653 tests (one ignored), build
  and independent actual Save/History/Revert/Save; merged as `fac3d1e`.
  Evidence: `/tmp/rustpy-structural-owner-native/` and
  `/tmp/rustpy-local-history-root-native/`.
  CRLF LSP boundary fix `0e5c4a5` passed Clippy, all 52 LSP tests, build and
  independent real-stdio Unicode/CRLF probes under UTF-8, UTF-16 and UTF-32;
  merged as `6293fea`. Evidence: `/tmp/rustpy-lsp-crlf-independent-stdio.log`.
  Fallible encoding consumers `aff9f0c` passed author full workspace gates
  (2,476 passed, zero failed, 17 ignored), build/stdio and independent strict
  decoding, oracle and native failed-save/reload checks. Generic undeclared
  invalid UTF-8 Latin-1 fallback remains deliberate, not CPython parity.
  Encoding integration includes independently reviewed test-only `f3446a7`:
  file-sync tests now own explicit temporary projects and synthetic event tests
  detach real watchers before replacing their channels. Previously ambient
  restored tabs could write repository files; an exact `# editor` prefix on
  launcher source caused root gate `90376` to fail before tests/build/stdio.
  Root restored the source byte-for-byte to HEAD and retained evidence at
  `/tmp/rustpy-file-sync-ambient-write-evidence.txt`; this failed gate is not a pass.
  The repair passed full UI tests (592 passed, one ignored), Clippy, ten repeated
  author file-sync runs and 33 independent repeated tests with unchanged source
  hashes. Encoding plus isolation merged cleanly as `6156a96`. Combined main
  source passed workspace Clippy, full tests (2,495 passed, zero failed, 17 ignored;
  116 targets) and desktop build. Gate `62031` exited 2 only because root used a
  nonexistent stdio script path; the tracked stdio regression rerun in `15749`
  passed all four cases. Logs: `/tmp/rustpy-foundation-combined-{clippy,tests,build}.log`
  and `/tmp/rustpy-foundation-combined-stdio-corrected.log`. Evidence: `/tmp/rustpy-encoding-independent/` and
  `/tmp/rustpy-vfs-test-isolation-evidence/outcomes.json`.
  Import ownership candidate `a27f144` retains suppression policy in analysis,
  facts in semantic and the actual optimizer in format. Independent source and
  44-line before/after probe reviews passed; root UI/LSP bridges are approved.
  First gate `33163` passed; merged encoding/CRLF candidate `b3be900` passed
  workspace Clippy, 954 affected tests (zero failures, two ignored), build and
  tracked stdio (`27761`). Native Optimize Imports saved expected Unicode source.
  Actual LSP organize-imports uncovered retained imports losing `noqa` comments;
  ownership merge is held for a reviewed comment-preservation repair in
  `crates/rustpy-format/src/imports.rs`. Evidence:
  `/tmp/rustpy-imports-owner-native/lsp-organize.log` (failed suppression case)
  and `optimized.png` (passing ordinary case); do not claim all native cases passed.
  Debugger column candidate `3b375e6` explicitly preserves debugpy scalar
  compatibility and converts incoming frame columns for actual poll, frame
  picker and Show Execution Point. It guards the previous caret if opening the
  target fails. Independent source review, workspace Clippy, 623 debugger/UI tests
  (zero failures, one ignored), build and tracked stdio passed. Root Xvfb exception,
  frame-picker and Show Execution Point probes plus a fresh independent repetition
  returned to the actual slash at 1:15; persisted caret column 14 confirms it.
  Evidence: `/tmp/rustpy-dap-column-native/` and `/tmp/rustpy-dap-column-review/`.
  Merged as `ddcd759`. Current combined source `d8cc617` passed workspace
  all-target Clippy with denied warnings, full tests (2,500 passed, zero failures,
  17 ignored; 116 targets), desktop build and all four tracked stdio cases;
  root gate `43135` closed successfully. Logs:
  `/tmp/rustpy-foundation-final-{clippy,tests,build,stdio}.log`. No whole
  column-conversion row mark is inferred.
  Next independent source work covers text undo tree/nested transactions and
  session scroll capture/restore in non-overlapping text and editor-view areas.
  Undo core `d4cb733` passed 50 tests, Clippy and independent 5,000-operation
  branch/prune/nested rollback stress. Connected Undo History and actual nested
  Code Cleanup are frozen at `1eb7edf` in `/tmp/rustpy-undo-owner`. Independent
  source review passed through `55c93e2`; the final delta corrects an unlabelled
  child-node display label. Final workspace Clippy, 643 text/UI tests (zero failures,
  one ignored) and build passed in `45996`. Root final-binary Xvfb restored an older
  Unicode branch and saved valid Python; a separate Code Cleanup followed by one
  Undo and Save restored the exact original unused import and unformatted statement.
  Evidence: `/tmp/rustpy-undo-ui-native/final-restored.png` and `cleanup-undone.png`.
  Independent final-binary Xvfb repeated branch restore and single-Undo restoration,
  and a cleanup-only control proved the command actually changes both inputs.
  Evidence: `/tmp/rustpy-undo-independent/native/outcomes.json`. Approved undo
  merged sequentially as `5040673`; integrated workspace gates remain pending.
  Session component `0da71e5` repairs the actual deferred-layout failure and passed
  seven focused cases and full UI gates. Root bridges are frozen at `cbbf440` in
  `/tmp/rustpy-session-ui`; independent source review found no remaining blockers.
  They capture real viewport rows separately from the caret, persist project/task
  positions, complete guarded background loads including empty documents, and
  cancel deferred restores on navigation while guarding failed cross-file opens.
  Final `cbbf440` passed workspace Clippy, 602 UI tests (one ignored) and build
  in `18043`. Root and independent fresh Xvfb launches restored real viewport line
  45 independently of caret (3,2), kept the pinned tab, and persisted those exact
  fields for a second launch. Evidence: `/tmp/rustpy-session-ui-native/` and
  `/tmp/rustpy-session-review-native/`. Session merged as `1c1d77c`; the sole module
  declaration conflict retained both session and undo modules. Independent merge
  review proved all accepted component files and call hooks preserved.
  Import comment repair `0557b29` passed 321 affected tests (one ignored), Clippy
  and independent 13 focused cases. Header and inline suppression targets are fixed;
  independent review found aliases still reorder inside outer isort/fmt-off regions.
  Repair `6e28a12` now passes independent source review and all 14 optimizer cases,
  author Clippy and 322 affected tests (one ignored). Root merged approved undo
  into the isolated candidate `7f5fbc7`; workspace Clippy passed and affected tests,
  build, tracked stdio and the unchanged actual LSP probe run in `19896`. Native
  directive-policy acceptance remains pending before integrating the import owner.
  Import owner `7f5fbc7` passed workspace Clippy, 915 affected tests (zero failures,
  two ignored), build, all four tracked stdio cases and the unchanged three-case
  actual LSP organize-imports probe. Root and independent Xvfb retained encoding
  headers, original suppression targets and Unicode; a root disabled-region check
  preserved alias order while removing the selected unused alias. Import merged
  as `4094a38`, with independent byte-for-byte integration review preserving both
  accepted undo/session bridges. Evidence: `/tmp/rustpy-imports-directives-native/`
  and `/tmp/import-review-final-native/`.
  Combined main gate `99250` passed workspace Clippy but full tests ended with
  2,545 passed, one failed, 17 ignored (117 targets). The sole failure is the
  existing missing-input-file fallback assertion in rustpy-run/process.rs:558;
  the child read pip output through the container's regular-file `/dev/null`,
  which was empty by the later test assertion. Root verified its regular-file
  mode without changing it. Build/stdio did not run after this failed test gate.
  A bounded independent run-stdin repair is active before retry/push.
  Project environment owner `2890b7c` passed independent seven tests and 185-line
  original-body/runtime parity. Its actual UI run/terminal consumers are connected
  at isolated `d3b0dd8`, source-approved. First gate `14518` failed Clippy on a
  now-test-only PathBuf import; final `37116` passed workspace Clippy, project/UI
  tests and build after scoping that import correctly. Actual native run/terminal
  acceptance remains pending. Shared diagnostic composition owner `7456e907`
  passed 119 analysis tests (one ignored), owner Clippy and independent seven
  focused cases/source review; client UI/LSP/CLI bridges remain pending.
  A read-only marker gap audit found active-tab/global-version remapping misses
  equal-version/background/net-zero edits, deleted bookmarks retained, sticky
  highlights lacking document identity, and exact-start fold affinity loss. The
  marker row stays partial; ordered per-document consumer regressions are needed.
  The independently authored stdin repair `204bf0e` uses a closed fallback pipe
  across ordinary run, debug and runtime type collection. It preserves real-file
  redirects and interactive unset/empty paths. Author run tests passed five repeats
  (150 executions); root independently passed all 30 run tests and the actual
  debug redirect/disappearance test. It merged sequentially after source review;
  `/dev/null` was not modified. The first root debug selector matched zero tests;
  corrected exact selector passed one real case, recorded separately.
  Project environment `d3b0dd8` passed 656 affected tests (one ignored), Clippy,
  build and independent actual run/new-terminal checks; it is now merged. Actual
  runs verify all root kinds and explicit PYTHONPATH precedence. Login-shell PATH
  adjustments and early terminal creation before interpreter discovery are legacy
  behavior, not fixed by this ownership relocation. An external saved interpreter
  outside discovery candidates also falls back to a discovered interpreter; retain
  that session-restoration gap for a dedicated follow-up. Root first native fixture
  used an invalid inside-project content root, then corrected it to supported external
  roots and verified the run. Failed early/reused terminal captures are retained;
  independent new-terminal acceptance after discovery verifies selected venv
  variables, executable and persisted choice. Evidence:
  `/tmp/rustpy-project-env-native/` and `/tmp/project-env-independent-native/`.
  Shared analysis client bridges are frozen at isolated `b3688c8` after UI/CLI
  and LSP agents edited disjoint files. They preserve stage order/stub/dictionary
  policies, client scheduling/cache/library enrich/inlays, and propagate cancellation
  without publishing partial/empty results. Root `91627` passed workspace Clippy,
  875 affected tests (two ignored), build and stdio; independent connected-source
  review approved the source, with fresh runtime acceptance pending.
  Further audited workspace-owner gaps are shared diagnostic integration and
  project-wide usage scan orchestration; a
  project duplicate-fragment detector was not found. Full workspace-layout ownership and these foundation rows remain partial.
  All foundation agents were explicitly created using `gpt-6.1-sol`; the user
  reaffirmed that model and superseded every historical Opus/Claude instruction.
  No nested delegation.
  Independent templates audit resolved all six original findings (source/process
  probes and existing regressions); no fresh template GUI check is claimed.
- The text-history audit originally found missing nested transactions and discarded
  redo branches. Both gaps are now fixed in the independently reviewed, connected
  implementation and verified on combined main; both roadmap rows are complete.
- CI formatting was incorrectly marked complete: its `|| true` masks failures,
  and the read-only formatting audit fails across 411 files. The CI row is partial
  until a reviewed mechanical formatting batch and strict gate are integrated;
  defer that broad edit until active source branches are integrated to avoid overlap.
  Audit log: `/tmp/rustpy-format-audit.log`.
- Roadmap: **76 items done `[x]`, 213 partly done `[~]`, 2 not started `[ ]`** (both `[ ]`
  lines only point at §6 items that are themselves `[~]`). The newest entries of the
  "Status log" at the end of `roadmap.md` describe what landed recently.
- All historical feature branches are merged; the new roadmap branches listed
  above remain subject to their final reviews and gates.
- All original review-backlog findings have now been independently rechecked
  and resolved; all six original QA groups were rechecked under Xvfb. New
  roadmap batches remain unmerged until their reviews and gates pass.

## Ground rules (the user asked for these)

1. **Never open the IDE window on the user's display.** It takes keyboard focus away from
   them. Run the GUI only through `scripts/smoke.sh`, which uses Xvfb, and look at the
   screenshot with an image viewer or the Read tool:

       RUSTPY_CONFIG_DIR=$(mktemp -d) RUSTPY_SMOKE_DELAY=6 scripts/smoke.sh <project-dir> \
           --open-file f.py --goto 7:12 --input-script steps.txt --screenshot out.png

   Input scripts (`crates/rustpy-ui/src/input_script.rs`) support `wait`, `move`, `click`,
   `dclick`, `rclick`, `drag`, `down`, `up`, `key NAME [mods]`, `type`, `typefast` and
   `paste`. `RUSTPY_SMOKE_DELAY` must be longer than the script. `type` trims leading
   spaces. Command-line modes that never open a window (`rustpy format`, `rustpy inspect`,
   `rustpy lsp`, `--version`) may run directly.
2. **Keep parallel agents few: about 6 at most across all workflows.** Queue the rest.
   Sub-agents use **gpt-6.1-sol** (user correction on 2026-10-11). Parallel branches that reimplement the same
   subsystem were the most expensive part of this project to merge, so give each branch an
   area nobody else is changing.
3. Never pass work off as finished when it isn't: build, clippy and the relevant tests must
   pass before you push, and UI changes need a headless smoke check.

## Toolchain and commands

- cargo: `$HOME/.cargo/bin/cargo` (it is not on `PATH` by default).
- The workspace MSRV is **Rust 1.85** (`rust-version` in `Cargo.toml`). Clippy enforces it,
  e.g. use `rustpy_core::floor_char_boundary` instead of `str::floor_char_boundary`.
- Gate before every push:

      cargo clippy --workspace --all-targets -q -- -D warnings
      cargo test -q -p <each crate you touched> -p rustpy-ui

  The full `cargo test --workspace --no-fail-fast` takes several minutes. One test is known
  to be flaky under load: `rustpy-run process::tests::runs_python_and_captures_output`.
- The GUI binary is `target/debug/rustpy` (`cargo build --bin rustpy`). Building only
  `-p rustpy-ui` does **not** refresh the binary that `scripts/smoke.sh` runs.
- Commit on `main` and `git push`. CI is in `.github/workflows/ci.yml`; releases are built by
  `release.yml`.

## Repository map

38 crates live under `crates/`. Most user-facing behaviour is in `rustpy-ui`:

- `crates/rustpy-ui/src/app.rs`: the `IdeApp` state, the action dispatcher
  (`handle_action`), menus and the frame (`ui`). It is huge and every branch touches it, so
  put new code in submodules under `crates/rustpy-ui/src/app/` (`run_launch.rs`,
  `background.rs`, `analysis_jobs.rs`, `git_workflows.rs`, `inplace_rename.rs`,
  `layout.rs`, `project_index.rs`, `settings_ui.rs`, …) and keep `app.rs` edits small.
- Editor: `crates/rustpy-ui/src/editor/` (`state.rs`, `view.rs`, `commands.rs`, …).
- Python intelligence: `rustpy-syntax` (rowan CST, incremental reparse), `rustpy-semantic`
  (resolver, inference, inspections, completion, usages and rename, refactorings),
  `rustpy-format` (Black-compatible formatter), `rustpy-index` (persistent symbol indexes).
- Run/debug/test: `rustpy-run`, `rustpy-debug` (DAP client for debugpy), `rustpy-test`.
- Other tools: `rustpy-vcs` (git), `rustpy-terminal`, `rustpy-db`, `rustpy-http`,
  `rustpy-notebook`, `rustpy-docker`, `rustpy-deploy`, `rustpy-ai`.
- Platform: `rustpy-settings`, `rustpy-plugins`, `rustpy-i18n`, `rustpy-net`,
  `rustpy-secrets`, `rustpy-updates`, `rustpy-cli` (the `rustpy` command line),
  `rustpy-lsp` (`rustpy lsp`).
- User documentation is in `docs/`; packaging scripts are in `packaging/`.

A settings page touches six places, and merges conflict on all of them: the `SettingsPage`
enum, `title()`, the `TREE` (sidebar) in `app/settings_ui.rs`, `page_modified`, the page
dispatch, and the id map in `app.rs` (`"shared-indexes" => SettingsPage::SharedIndexes`, …).

## Next steps, in order

### 1. Done: the git-remotes branch is merged (`fd7610a`)

Push dialog (Ctrl+Shift+K), Git › Manage Remotes, ask-pass prompts, background clone, and
the Rename dialog with its Refactoring Preview are on `main`. Shift+F6 still renames in place
through `app/inplace_rename.rs` and opens the dialog (`rename_ui::open_rename`) when that is
not possible. `GitPanel::git_jobs` holds the Git console jobs; `GitPanel::jobs` holds main's
worker status lines.

### 2. Done: the file-templates / fonts / external-tools branch is merged (`a000ea2`)

File and Code Templates (settings page, Save File as Template, New File from a template),
editor/UI font families with installed-font fallbacks, External Tools that run their program
directly, and accessible hints are on `main`. Main's keymap model and Project view keyboard
handling were kept; the branch's alternatives were dropped. Follow-up fixes for its last
review findings are merged (they are listed in `docs/review-backlog.md`):
- a Project-scheme draft that survives closing Settings or the project and is saved to the
  wrong store;
- unbounded `#if` nesting in templates;
- a template budget that counts bytes rather than work;
- Save replacing a template of the same name;
- root-anchored `.gitignore` template patterns;
- `.yml`/`.htm` refused by the YAML/HTML templates.

### Paused work (2026-10-10)

Work was paused at the user's request while four agents were checking the review backlog of
four areas. Their unfinished, unreviewed changes are committed as WIP on branches (also on
`origin`). Build, test and review each one before merging, or redo the area:

| Area | Branch on origin | Local branch |
|---|---|---|
| Proxy, certificates, passwords | `paused/backlog-netsec` | `worktree-wf_3e9c8ed9-af8-1` |
| Symbol index | `paused/backlog-index` | `worktree-wf_3e9c8ed9-af8-2` |
| Plugins | `paused/backlog-plugins` | `worktree-wf_3e9c8ed9-af8-3` |
| Run/test configurations | `paused/backlog-runtest` | `worktree-wf_3e9c8ed9-af8-4` |

All resumed work is built, tested, independently reviewed and merged: plugins
`6f39a3a`, run/test `1a32534`, networking/secrets `c9595a1`, index `a3873f9`.
The original paused branches remain on origin as historical checkpoints.

### 3. Work through `docs/review-backlog.md`

The open findings of merged branches whose review did not finish: core infrastructure,
rendered docs, debugger 2, code insight 2, run/test configurations, proxy/certificates/
passwords, symbol index, plugins UI and the Git rework. The two worst are already fixed: the
exponential inference blow-up and the analysis-database deadlock. Re-check each finding
against the current code before fixing it.

### 4. Re-verify the QA-sweep bugs

These bugs were found by driving the real UI headlessly. Fixes for all of them were merged,
but half of the fix batches were stopped before their review. Reproduce each one with
`scripts/smoke.sh`:

- Find/replace: the Replace bar skipping every other match; Replace in Files (regex `^`/`$`,
  open unmodified tabs left stale); Ctrl+R/Ctrl+F with a multi-line selection; Enter in the
  Find bar; focus after navigating with the Find bar open.
- Focus: Project view keyboard focus (arrows, Delete, typing); speed search in the Recent
  Files/Bookmarks/Recent Locations popups; Back/Forward recording for Search Everywhere, Go
  to File/Symbol/Line and File Structure; Enter in the Git Branches name field; Settings
  focusing its search field; Keymap recorder (IDE-wide chords, Esc, preset bindings after a
  change).
- Tabs: closing a background tab switches the active editor; Reopen Closed Tab after Close
  Other Tabs; tab strip overflow; tool window Maximize; soft-wrap Up/Down.
- Rename: Enter in an in-place rename or Extract Variable session; renaming class
  attributes or dataclass fields from their declaration; refusing an existing name.
- Run: "+ Python"/"+ pytest" overwriting configurations; text fields losing keystrokes;
  Escape in the Breakpoints and Run/Debug Configurations dialogs; Rerun of an evicted
  temporary configuration; Stop for coverage and profile runs; ▶ on a test method in a class;
  Ctrl+Shift+F9 in a test file.
- Debugger and console: Run to Cursor leaving a breakpoint; `input()` while debugging;
  interpreter options with debugging; console completion breaking the tool window; long
  status messages in the Debug window; console Stop restarting the console.

### 5. Continue the roadmap

Most `[~]` items are in §2 Python intelligence (80), §1 Editor (53), §6 Tools (17),
§3 Run/debug/test (14) and §4 VCS (10). A process that worked:

1. Take one section and compare each `[~]` item's text with the code (a gap analysis).
   List concrete missing behaviours, each with a PyCharm reference and a repro.
2. Fix a small batch per area on a branch, with unit tests and a headless smoke check.
3. Have an independent reviewer try to break the fix (re-run the repros, look for
   regressions and data-loss risks). Fix what it finds before merging.
4. Merge one branch at a time onto the current `main`. Then update the roadmap marks and
   add a status-log entry.

## Merge helpers

- `scripts/dev/conflict_hunks.py FILE [first [last]]` prints each conflict hunk with both
  sides.
- `scripts/dev/merge_struct_fields.py FILE "let mut app = Self {"` three-way merges a
  one-line struct literal: fields added on either side are kept, fields removed on either
  side are dropped. Most branches add fields to the `IdeApp` initializer in `app.rs`, so this
  conflict comes up almost every time.

Recurring conflict spots:
- `mod` lists in `app.rs` and `lib.rs`: keep both;
- the `IdeApp` field list and initializer;
- settings pages (see the repository map);
- the Run, View and VCS menu action lists: take the union;
- test modules: keep both, closing the first test before the second.

## Housekeeping

- Agent worktrees from earlier work are still under `.claude/worktrees/`, with local
  branches named `worktree-wf_*`. The four resumed branches are merged; fresh backlog
  repair branches are active, so check their status before removing anything. Cached
  branch build output is retained for validation (cargo `target` folders reach
  5–20 GB each). Remove worktrees you no longer need with
  `git worktree remove --force <path>`, then `git worktree prune`.
- `docs/review-backlog.md` and the status log in `roadmap.md` are the running record. Keep
  them current when you merge.
