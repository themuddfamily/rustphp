# Handoff: continuing RustPy

RustPy is a clone of rustphp PyCharm written in Rust (egui/eframe 0.36). The goal is
**"Create a clone of rustphp PyCharm using Rust: start with a roadmap.md listing every
PyCharm feature, then work through each feature."** `roadmap.md` (added in `c0c3182`) is
that list. This file tells the next agent where the work stands and how to continue it.

## Where things stand (2026-10-12)

Current production checkpoint is integrated Main `b152a62`: navigation/tool stripes and kernel-bound debugger startup are merged, but unpublished. Its actual full gate fails one CLI endpoint fixture test (2,855 passed, one failed, 17 ignored); fmt and strict workspace Clippy pass. All 91 actual executable originals/copies and 1,566 source files were audited before cache reuse. The original failure remains authoritative even though independent immutable CLI111/debug47 replays pass.

Fixture-only `cfde60be` repairs premature endpoint teardown by awaiting a parent receipt written after the unchanged successful exit request. Independent source review approved it. Root gate **87886 closes0** at `/tmp/rustpy-registry-exit-receipt-gate/metadata.json`, frozen source `/tmp/rustpy-registry-exit-receipt-source`; fmt/strict CLI all-target Clippy/full111 tests pass. Root verifies all1566source pins and the actual original/copied executable before cache reuse, `/tmp/rustpy-registry-exit-receipt-gate/root-acceptance-audit.json`. Independent copied fullCLI replay fails110/1 in unchanged immediate lock-release test, `/tmp/rustpy-owned-debug-independent-sol-2d36pjie/metadata.json`; receipt fixture passes there, but independent fullCLI acceptance is not approved. A real owned-child fork-before-exec causal fixture is in preparation; no weakened assertions/parallelism/deadlines or passing-only retry. Insight3 cache is currently free after Root audit; authors may not run Cargo/cache without Root gate coordination. Initial disk preflight failed before Cargo; guarded incremental-only reclamation2140 retained all source/binary evidence and freed6.99GB. Do not publish before accepted integration and fresh full Main gates, doctests, desktop build and native checks.

Window lifecycle candidate `cdd8684e` and shortcut repair `738fedac` remain unmerged. Accepted native scopes now include notebook Save/Discard/Cancel, local dirty-tab and global file `--wait` Save/Discard/Cancel, native Exit wait release, staged document Discard→Cancel, and actual managed Run Cancel/Commit with exact child survival/removal before cleanup. Wider managed-process wait, multi-owner wait and native Setup coverage remain pending; new independent preparations are in progress. Real offline venv Setup exists but uncontrolled duration means source review alone does not prove its native lifecycle.

The four paused branches and previous QA sweep have historical completion evidence below. **All291 roadmap rows remain in scope:81 complete,208 partial,two blank. Four findings are OPEN.** All agents use GPT-6.1-sol, overriding the attachment's Opus instruction. Current continuation state is `/tmp/rustpy-continuation-20261012-sol-state-7.json`; inspect actual handles/metadata rather than relying on stale collection-time entries.

### Verification record (older entries describe state at collection time)

- Actual composed managed Run+cleanfilewait Cancel95267/Commit17773 are live with independently Source-approved exact child liveness at every pending snapshot, including named process consent. `/tmp/rustpy-final-cdd-native-managed-run-wait-{cancel,commit}-run-1`, corrected readonly proof26f9b5d. Fresh two-owner dirtyfilewait diagnostic/cases and real Settings interpreter-page diagnostic are in Source preparation. Workspace-layout independent audit finds all18 named libraries and launcher connected; Root caught/corrects reviewer’s erroneous all18 UI-direct-dependency claim (16 direct, LSP connected through launcher), completion decision pending corrected review.

- GLOBAL file-wait Save actual86270 is Root/independently accepted: allsix captures/full dirty three-line buffer/global dialogs, exact75-byte saved file SHA f369e4e1574bc3803207ea4466f8d8f87f210ecedbc81ba2e2ae52c5251f300b, both originalowner/waiter0 beforecleanup, full typed certificate/atomic retirement and zero signals/survivors,1,817 strict checks. `/tmp/rustpy-final-cdd-native-global-dirty-wait-save-preparation/{root-acceptance,independent-global-dirty-wait-save-acceptance}.json`. Independent Main copied CLI111/0/0 and debug47/0/0 replay preserves original fullgate failure. CLI fixture repaircfde60be is Source-approved; first Root gate preflight stops beforeCargo due<6GiB free after retaining91actual executables. Root2140 guarded inactive insight3 incremental-only reclamation closes0:6,990,132,233bytes reclaimed,11,864,387,584free; all182 old/new Main immutable executables and91current actual originals/source pins match pre/post. `/tmp/rustpy-inactive-insight3-incremental-reclaim-after-main-failure-20261012.json`. Fresh Root87886 exactcfde CLI gate is live, fmt0/strictCLIalltargetsClippy running followed by fullCLIalltargets; `/tmp/rustpy-registry-exit-receipt-gate/metadata.json`, frozen `/tmp/rustpy-registry-exit-receipt-source`. CacheRootexclusive87886. New CLI finding is explicitly OPEN until accepted runtime/Main integration.

- **Fresh integrated Main b152 full gate79477 closes101; no publication.** Fmt/strict locked workspace all-target Clippy pass; actual workspace all-targets records2,855 passed/one failed/17 ignored across91 actual executables. Failure is unchanged CLI `actual_two_process_routing_wait_disconnect_rejection_and_crash_pruning`, line540 remaining endpoint `exit` request returns `Unreachable("the connection was closed")`; doctests/build do not run. Root46510 verifies all1,566 source pins/all91 actual original+copied executables before reuse, `/tmp/rustpy-debug-navigation-main-final-gate/root-failed-runtime-audit.json`. Independent Source reviews identify fixture shutdown ordering: `Incoming.accept` only queues an mpsc response and fixture child immediately exits, allowing process termination before serve thread writes/flushed TCP reply. This is a supported causal candidate, not proof of a production routing defect. Isolated explicit parent-after-success acknowledgment fixture repair and immutable independent CLI/debug replays are in progress; original101 remains preserved. Actual GLOBAL file-wait Save86270 is collecting with Source-approved complete75-byte fixture and full guarded retirement checks. Current Main docs remain production-byte-identical to frozenb152.

- **Fresh GLOBAL file-wait Cancel/Discard run2 and actual managed Run Cancel/Commit are Root/independently accepted at their stated scopes.** Lowercase-only run2 preserves prior failed uppercase artifacts. Actual47217/35004 collection/checker0; allseven/six captures prove complete three-line dirty buffers and global dialogs, pending exact waiter/owner through Cancel (1,805 checks), and both original0 with complete typed certificate/atomic retirement/empty registry/unchanged disk after Discard (1,806). `/tmp/rustpy-final-cdd-native-global-dirty-wait-{cancel,discard}-run2-preparation/{root-acceptance,independent-global-dirty-wait-acceptance}.json`. Actual managed3116/46846 collection/checker0; allfive/four captures prove named Run consent and retained running panel after Cancel. Exact child2977556/start51929281 remains alive after Cancel with unchanged owner/session/registry/noCP (1,660); exact child2977575/start51929424 has no `/proc` stat after original owner0, before any cleanup, with zero harness signals and independently recomputed typed BLAKE3 retirement certificate (1,674). `/tmp/rustpy-final-cdd-native-managed-run-{cancel,commit}-run-1/{root-acceptance,independent-semantic-native-helpers}.json`. Global Save, managed-process wait, native Setup and broader multi-owner coverage remain pending. Real Setup UI/source map is `/tmp/rustpy-real-native-setup-gap-20261012.md`; its ordinary offline venv task duration is uncontrolled, so source review alone does not prove native child retention/cancellation. Main79477 remains live; nothing published and no roadmap mark changes.

- **Current integrated Main b152a62 fresh gate is live (Root79477); fmt and strict locked workspace all-target Clippy pass, full workspace tests are compiling/running.** `/tmp/rustpy-debug-navigation-main-final-gate/metadata.json` and frozen `/tmp/rustpy-debug-navigation-main-final-source` are authoritative. Explicit doctests and desktop build remain queued; no publication or full-suite success claimed. Insight3 cache remains Root-exclusive until closure and original/copy provenance audit. Previous goal turn only acknowledged the model correction (no progress); this continuation polls the actual live handle and advances runtime review.
- Both fresh GLOBAL dirty-file `--wait` cases close collection/checker0 but **fail native full-buffer preparation**: uppercase `GLOBAL` typing opens Search Everywhere, and actual editor retains only `# native answer = 41` plus `print(answer)`. All seven Cancel/six Discard captures are Root/independently reviewed. Mechanical pending/Cancel and guarded Discard retirement evidence does not accept the intended complete marker case. Original artifacts and failure reports remain preserved under `/tmp/rustpy-final-cdd-native-global-dirty-wait-{cancel,discard}-preparation/{root-semantic-failure,independent-global-dirty-wait-semantic-failure}.json`. Separate fresh lowercase fixtures are being prepared; the original uppercase shortcut repair738 remains independently accepted and unmerged, with its OPEN finding unchanged.
- Actual managed Run/process-consent diagnostic is Root/independently accepted at bounded scope: Root14074 collection0, all four real captures show running `managed_process` and the named process in global Quit consent. Timestamped exact direct child2936097/start51838369, owner2935964/start51836637, `/usr/bin/python3.12`/script argv and owned environment prove actual live process before consent capture; source/helper/interpreter/fixture pins verified afterward. `/tmp/rustpy-final-cdd-native-managed-run-diagnostic-run-1/{root-acceptance,independent-semantic-native-helpers}.json`. Continue580,470 and Cancel575,494 are observed; separate real Cancel/guarded Commit cases are being prepared. Harness cleanup is teardown, not application consent. Native Setup and wider lifecycle coverage remain pending; all291 roadmap requirements remain intact.

- **Debug kernel-bound endpoint160b8cb is sequentially integrated into Main; fresh integrated workspace gate required before push.** Corrected unchanged Maina8 baselinea0d85244 actual32082 repeats controlled external-bind Errno98 (zero passed/one failed/41 filtered); Root verifies all source/actual original/copied artifact before reuse. Repaired160b8cb actual65803 passes fmt/strictdebugall-targetClippy/full47/0/0 defaultparallel; Root verifies all1,566source pins/actual executable original+copy, `/tmp/rustpy-debug-owned-endpoint-green-gate-4/root-green-acceptance-audit.json`. Independent copied replay also47/0/0, sameSource/copy hashes and ownedclosedPIPE/displayunset, `/tmp/rustpy-owned-debug-independent-sol-wc2asr8g/metadata.json`. Python bootstrap delegates normal CLI once, binds kernelport0, authenticates actual child endpoint and preserves interpreter/argv/input/options/cancellation/deadlines. Original Mainfailure/with-header failures remain recorded; original separate Starting cause is still unknown. OPEN finding remains pending integrated Main verification/publication; whole291 scope unchanged.

- Full local dirty-tab --wait Cancel→Discard is Root/independently accepted: actual15304 collection/checker0,1,722 strict checks and allseven real views confirm complete dirty marker/source, actual local Cancel retention, unchanged disk/tokens/registry/noCP and pending exact CLI through all retention stages; explicit Don’tSave closes only actual tab and originalwaiter exits0 beforecleanup while exact project owner stayslive. `/tmp/rustpy-final-cdd-native-dirty-tab-wait-cancel-discard-run1-preparation/{root-acceptance,independent-semantic-native-helpers}.json`. Broader globalQuit/managedprocess wait remains required and has separate preparation workstreams.
- Actual diagnostic37166 closes101 (zero passed/one failed/46 filtered): after first Stop3 with absent markerfile, Continue leaves another Stopped breakpoint3 with markerfile present/empty, childalive, no pending/errors. This supports the with-header repeat-stop fixture diagnosis; no production exit-code bug inferred. `/tmp/rustpy-debug-exit-diagnostic-gate/{metadata,root-diagnostic-audit}.json` verifies all source/original/copied artifacts before reuse. Independently reviewed script-only160b8cb replaces with-header with explicit open/write/close, retaining breakpoint3 beforefilecreation, exact-once append, oneContinue→exit0, all assertions/30s and production. Identical corrected fixturebfba28 on isolated unchanged Maina8 baselinea0d85244 has only cfgtest export/fixture; Root32082 corrected baselineRED is collecting before fresh full repaired GREEN. Original with-header failure/evidence remain preserved.

- Clean native Exit→forwarded --wait release run2 is Root/independently accepted: actual Root32350 collection/checker0, allthree real views show local Exit RustPy confirmation; explicit observed Exit is followed by both originalowner/waiter0 beforecleanup, exact closed revision1/emptyregistry/noCP/originaldisk,1,686 strict checks. `/tmp/rustpy-final-cdd-native-native-exit-wait-run2-preparation/{root-acceptance,independent-native-exit-wait-acceptance}.json`. Terminaltool1/Xbroken remains truthful, originalfailedrun1 preserved. Local dirty-tab diagnostic16674 accepts four views/1,629 checks/full dirty marker/actual local modal/pending waiter; full Cancel→Discard actual15304 is now collecting with independently Source-approved observed buttons and tightened owner identity/non-zombie guards.
- Fresh debug endpoint gate3 exact03897e5 passes fmt/strictdebugClippy and all41old tests, but actualfull47 records46pass/onefail: unchanged causal fixture reaches original breakpoint then timesout its Continue→TerminatedSome0 assertion. `/tmp/rustpy-debug-owned-endpoint-green-gate-3/{metadata,root-failed-runtime-audit}.json` preserves all1,566source pins/actual original+copied executable before reuse. Source review suggests repeated with-header breakpoint after append, not proven lostexitstatus. Diagnostic-onlyb6b5b081 preserves script/assertions/30s and adds failure state/frames/marker/child output; Root37166 focused diagnostic is collecting. No passing-only rerun or whole debug acceptance/push.

- Notebook Discard fresh run2 is Root/independently accepted at bounded singleton guarded-Quit scope: Root56433 collection0/checker0, allsix actual views retain full dirty cell marker and real notebook modal, original full disk bytes/JSON unchanged, actual originalexit0 before cleanup and after-quit snapshot, complete typed certificate recomputed independently. `/tmp/rustpy-final-cdd-native-notebook-discard-run-2/{root-acceptance,independent-notebook-discard-review}.json`. Final xdotool1 remains explicitly tool_success=false with actual X connection broken stderr; exact owned terminal outcome and full certificate authorize acceptance, not tool-success fiction. Failed run1 remains preserved. Native-exit wait run1 actual67645 fails unchanged15s owner-exit observation because an actual local Exit RustPy confirmation awaits explicit Exit; Root/author view supports559,486, no production defect inferred. Fresh complete confirmation case is being prepared. Dirty-tab wait diagnostic correctedargv16674 collection/checker0 and allfour Root views show full dirty marker/real Unsaved Changes modal; full Cancel/discard acceptance remains pending.
- Debug endpoint repair5b08f7f is independently Source-approved after six review concerns were corrected; kernelport0/authenticated asynchronous child endpoint, exact CLI delegation and bounded owned cleanup preserve original fixtures/deadlines. Initial exact gate16319 fails fmt only, narrow Cargo-format4111fb3 follows; next Root43146 gate fails strict debug Clippy only because the old port accessor is now production-unused. Neither gate ran tests; both preserved separately. Narrow test-only accessor correction and fresh gate remain required before runtime approval or Main integration.

- **Debugger handoff causal RED is now independently verified.** Exact fixture-only5ddda8d against unchanged Main debug production, installed debugpy1.8.22, Root62530 closes101: zero passed/one failed/41 filtered. Fixture-owned external PID2913172 binds41431 after actual OS-listener handoff; real debugpy terminates1 with explicit Errno98. All1,564 source pins and actual original/copied executable verified before reuse; `/tmp/rustpy-debug-port-race-red-gate/{metadata,root-red-audit}.json`. This proves controlled handoff contention, not the original unknown occupier or separate Starting timeout. Kernel-assigned port0/authenticated startup-endpoint repair is in progress in an isolated branch; original deadlines/assertions remain unchanged.
- Clean forwarded file-tab `--wait` is Root/independently accepted: Root15325 collection0, strict checker0, allthree real captures show actual clean tab before closure and absent after CtrlF4 with project owner still alive. Before-close waiter is actually pending with exact CLI actor; original waiter exits0 before teardown, owner/token/registry/disk/noCP remain unchanged. `/tmp/rustpy-final-cdd-native-wait-preparation/{root-acceptance,independent-wait-acceptance}.json`. Initial prehelper127 due literal PATH remains preserved. Dirty Cancel, native owner exit and managed/global Quit wait scopes remain pending.
- Notebook Save actualRoot52373 collection0/checker0 and allsix Root views show full edited cell/dirty tab/actual notebook Save modal; exact saved full notebook JSON/bytes and full guarded retirement certificate pass. Independent actual review accepts allsix captures, full saved JSON and recomputed typed certificate; `/tmp/rustpy-final-cdd-native-notebook-save-run-1/{root-acceptance,independent-notebook-save-review}.json` records1,715 strict checks. Notebook Discard actualRoot35399 is incomplete and unaccepted: final xdotool click exits1 while original application wrapper already exits0; missing after-quit snapshot/exited step/final verification. The original helper did not preserve tool stderr/stdout, so exact tool-failure cause is unknown. `/tmp/rustpy-final-cdd-native-notebook-discard-run-1/root-incomplete-report.json`. A fresh explicit terminal-input observation case is being prepared; original evidence/helper stay preserved. Overflow Database show/hide is independently accepted for bounded activation/editor-focus scope; broader foundation marks remain unchanged.

- **Integrated navigation Maina8 workspace gate21382 failed; Main is not published.** Fmt and strict locked workspace all-target Clippy pass; actual full all-target tests record2,847 passed/two failed/17 ignored across91 runtime targets. Both failures are in unchanged rustpy-debug: breakpoint_stop_variables_and_continue reports debugpy exit1/Errno98 address already in use; simultaneous sessions9101 remainsStarting at unchanged30s deadline, exact underlying cause unknown. Doctests/build never run after101. Root5794 verified all1,563 sources and91 actual originals/copies before reuse, `/tmp/rustpy-navigation-main-final-gate/root-failed-runtime-audit.json`. One independent full default-parallel immutable debug replay passes41/0/0, exact source/copy hashes; `/tmp/rustpy-main-debug-independent-sol-bwbt6ues/metadata.json`. It does not erase the original failure. Source port lease releases its OS listener before debugpy binds, retaining only process-local logical reservation; an external bind race is possible, actual occupying process unrecorded. Isolated deterministic causal fixture investigation precedes production repair. No assertion/deadline/parallelism weakening or passing-rerun-only publication.
- Notebook Cancel is accepted for observable full-cell retention only: actual26-step Root43637 collection0, strict40753 all1,704 and Root/independent all7 views confirm full lowercase marker/original cell source, actual .ipynb Save/Don’tSave/Cancel modal, Escape retaining dirty cell, unchanged original disk JSON/session/registry/noCP/live owner and unstarted kernel. `/tmp/rustpy-final-cdd-native-notebook-cancel-run-1/{root-acceptance,semantic-review-native-helpers}.json`. Expected-model pins do not prove hidden live metadata. Actual Save point603,448 and Discard622,473 are observed in Notebook modal; separate fresh exact-serialized-model Save and original-byte Discard cases are being prepared. Native stripes Projecthide/show/editor typing/Learn/More diagnostic32068 is Root/independent accepted at bounded scope; actual overflow Database show/hide collection1460 is running. Basic --wait file-close source review is pending, preserving CtrlF4 binding and explicit before-close waiter evidence.

- **Navigation/tool-stripes bdc is sequentially integrated into Main; fresh integrated workspace verification is required before push.** Independent complete production-diff review approves persistent edge reservation, existing action routing/safe-mode/editor focus, navigation key ownership/one-shot reveal and unchanged settings serialization. Native interaction bundle3 passes Root/independent all8 captures: manual wheel000–011→024–037 persists across3s idle, End reveals/selects079, Enter opens actual sibling079/value79, and complete lowercase marker reaches its editor. `/tmp/rustpy-navigation-native-interaction-bundle-3/root-acceptance.json`. Prior unfocused bundle2 failed and is retained. Native stripe activation and wider foundation rows remain pending; roadmap counts do not advance.
- Staged two-document Discard–Cancel run3 is actually accepted at bounded scope: original focus capture restored, full A/B markers/both dirty tabs, actual A Don’t Save→B prompt→Escape, both full dirty buffers retained. Actual collection66716 closed0 in99.83s and checker1735/Root+independent all8 views/source/identity/unchanged disks/session/registry/noCommit/live owner pass; `/tmp/rustpy-final-cdd-native-staged-discard-cancel-run-3/{root-acceptance,semantic-review-native-helpers}.json`. Run1 timeout and run2 absent-A semantic failures remain preserved.
- Shortcut738 native uppercase repair is accepted on the exact original22-step/1ms typing reproduction: all1693 strict checks and Root/independent all6 views confirm full uppercase marker and original two lines stay dirty before/after Escape, actual Save/Don’t Save/Cancel modal and closed Search Everywhere. `/tmp/rustpy-clean-shift-native-dirty-cancel-run-1/root-acceptance.json`, immutable13f75dba launcher. Source/full workspace and copied replay acceptance are recorded below; shortcut/Main integration remains pending so its OPEN finding does not yet change. Notebook open/focus diagnostic7431 is collecting; Notebook decisions/--wait remain required.

- **Current unmerged shortcut repair738fedac is independently source/runtime accepted.** Ordered completed clean Shift taps invalidate on text/other keys/pointer input and reset at actual dialog/Quit ownership boundaries. Six unchanged real-editor causal fixtures, eight helper cases and two actual ownership cases all pass. Root74379 closed0: fmt, strict locked workspace all-target Clippy, full workspace all-target tests **3,000 passed/zero failed/17 ignored across93 actual runtime targets**, build; Root59298 verified all1,577 source pins and94 actual original/copied artifacts before cache reuse. `/tmp/rustpy-clean-shift-green-gate/{metadata,root-acceptance-audit}.json`. Independent five-copy replay passes1,052/0/1ignore and all16 gesture cases, `/tmp/rustpy-shift-independent-sol-s5uiq1rz/metadata.json`. Native uppercase case/Main integration remain required; Double Shift finding stays OPEN until accepted integration. All agents use GPT-6.1-sol, overriding the original attachment's Opus instruction.
- Navigation wheel failure is now source/trace explained as a fixture pointer outside the auto-shrunk interactive content rectangle. Narrow74df row-hit-x correction and Root formattingbdc preserve production, timing and original assertions. Actual corrected3460 gate passes fmt/strict UI Clippy/full UI+i18n **732/0/1ignore**/build; Root8198 checks all source/original/copied artifacts and independent replay repeats732/0/1. `/tmp/rustpy-navigation-corrected-green-gate-2/{metadata,root-acceptance-audit}.json` and `/tmp/rustpy-navigation-independent-sol-1i8cz9ss/metadata.json`. Actual Xvfb diagnostic17533 and Root/independent four-capture review prove AltHome breadcrumb focus, Down chooser and Escape/full editor typing only; `/tmp/rustpy-navigation-native-diagnostic-bundle/root-diagnostic-acceptance.json`. Fresh actual wheel/idle/keyboard reveal/selected sibling opening collection43819 is running; native interaction/Main integration/full foundation rows remain pending. Original49 runtime and fmt-only74 failure evidence stay preserved.
- Two-document staged Discard–Cancel failures remain preserved and unaccepted. Opener diagnostic proves two full dirty buffers and same authenticated owner. Full40-step run1 collection0 nevertheless fails strict owner-liveness after1,767 checks, actual launcher124, despite all11 captures showing retention; smoke120 expiry is supported, exact termination timestamp unrecorded. Shorter35-step run2 collection0 and strict1,723 pass but visual semantics FAIL: omitted initial capture lost A focus/input, A never became dirty, first prompt is B and second expected modal is absent with control-expired toast. `/tmp/rustpy-final-cdd-native-staged-discard-cancel-run-2/{root-semantic-failure,semantic-review-native-helpers}.json`; initial wrong evidence-directory checker invocation is separately preserved, corrected invocation has its own report. Fresh run3 restores initial-A real focus capture while retaining other redundant observation removals; same120 deadline and full markers/prompt order/liveness/state assertions. Notebook and --wait remain required.

- Independently repaired bounded owner-adapter early-validation stale discovery: original21196 closed101 (four passed/two failed), repaire50f88d author45979 and independent copied replay both6/0/0,746 filtered. Bound endpoint invalidation preserves foreign endpoint discovery; all six fixture bodies unchanged. Exact frozen base82 plus repaired module/export scope, `/tmp/rustpy-window-owner-adapter-green-evidence/metadata.json` and `/tmp/rustpy-owner-independent-sol-tq88dly3/metadata.json`; not whole connected UI approval.
- Tracked Quit reply delivery repair67c81db independently passes scoped strict CLI Clippy/full168/0/0 and copied168/0/0. Originala186 actual queued-before-deadline/write-after-deadline regression failed; repair45629 enforces absolute deadline before/chunk/flush delivery, narrow67 closure type fix follows preserved compile-only failure. `/tmp/rustpy-control-delivery-final/replay.metadata.json`. Successful kernel write is not a peer ACK; whole native Quit remains pending.
- **Published Main production checkpoint is verified `a078619e416a74624a2d65b77f871e08e4217dca`; subsequent documentation commits retain byte-identical production.** Accepted editor-layout/schema/detached-scroll production merged sequentially asb53a1945. Fresh exact-Main gate89325 closed0: fmt, strict locked workspace all-target Clippy, **2,842 passed /zero failed /17 ignored /127 targets**, actual desktop build and seven stdio checks. `/tmp/rustpy-layout-main-gate/metadata.json` retains exact ALLtracked source pins, logs and nine actual copied binaries (seven UI/settings, search workspace_scope and launcher). Original artifact parser omitted relative Cargo paths; after closure all actual copies were verified before cache reuse. Launcher SHA3912fd297c551812a845d543d2c5c76e31280b912bc6d9c866b16952e098dd03. Fresh two-case Xvfb startup/run and edit/save/run passed exact bytes/console output; both captures viewed independently and by root, all owned actors closed; `/tmp/rustpy-layout-main-native/outcomes.json`. Edit teardown retains four BadWindow messages. Push87025 closed0 and actual git ls-remote verified exacta078; `/tmp/rustpy-layout-main-gate/publication.json`. This documentation checkpoint follows the verified push.
- Candidatee3e0c53915a58afc42fdbb5dfedeed3a9141cc6d full gate12942 **closed0**: fmt, strict locked workspace all-target Clippy, **2,842 passed / zero failed /17 ignored /127 targets**, actual desktop build and seven real stdio checks. `/tmp/rustpy-detached-full-gate/metadata.json` retains exact source, commands/raw logs, seven actual UI/settings executable copies and immutable launcher SHA87e61168d3eecd222dcd9effb62b019bc97c854c2ab4d4da65439952f7e43ed6. Final artifact parser was corrected after closure to accept root-cache executable paths; all copies were verified before cache reuse. Af8 cache is root-exclusive for fresh Main checks.
- Layout acceptance includes prior independent settings/UI tests and full017 gate2,839/0/17, actual side/stacked ratio drags and reopen, order/pinning/group/global active states, async21MiB real Load preserving600/9/580, and actual detached geometry/native identity. `/tmp/rustpy-editor-layout-native/outcomes.json` retains16 viewed captures and original failing detached-scroll28→0. Root actual causal rendering RED40615 and selection RED24219 retain original failing source/exes/logs. Repaire3 exclusively renders the detached editor and reanchors scroll through read-only EditorState, preserving selections/multiple carets/goals and unloaded pending positions.
- Repaire3 affected gate21268 passed714 UI/i18n tests, strict Clippy/build; independent first full replay75255 had an existing passive_hover30s debugger readiness timeout (UI711/1/1ignore+i18n2), cause **unknown**, separately preserved `/tmp/rustpy-detached-reanchor-independent/metadata.json`. Authorized fresh same-immutable unfiltered/defaultparallel replay51565 passed714/0/1ignore with exact source/copy pins, `/tmp/rustpy-detached-reanchor-independent-repeat/metadata.json`. No assertion/deadline/parallelism changes. Five independent repair native stages passed, all12 actual root/child captures viewed: childtop29/saved36/3/28 persists through same-XID pin/reorder/bounds/reopen; actual Reattach destroys child and root/finalreopen preserves28/None. `/tmp/rustpy-detached-scroll-native/outcomes.json` retains warnings, exact pins and closed owned actors. Earlier native fixture/compile failures remain archived.
- **Roadmap remains81 complete/208 partial/two blank; all291 rows stay in scope.** Four paused branches and prior QA sweep are complete in historical evidence. Prior workspace backend/caller/routing batches are independently accepted, merged and published. Layout persistence is now merged, but full previous-window cohort restore, coordinated guarded Quit, admission/lifecycle wiring and broader foundation rows remain unfinished. No whole-feature completion from isolated service tests.
- RestoreCoordinator clean18eadbd32a34f8217d1a28be5d2285de83764cf8 `/tmp/rustpy-window-restore-coordinator` is independently source/runtime accepted212/0/0; `/tmp/rustpy-window-restore-independent/replay.metadata.json`. Exact child nonce-bound transient publication receipts plus paired generations/current primary and child token membership close earlier source findings. Original604124/2 failure, later enum/testcompile failures,679210 green and causal5dab two-membership failures retain source/logs/exes; original first detached helper OS wait status is unrecoverable, no invented cleanup proof. Checked c028 WindowSessionStore dependency is reused exactly. Actual UI startup/owner lifetime integration remains root-owned and pending.
- Typed Quit IPC clean9b173be `/tmp/rustpy-quit-ipc` is independently source/runtime accepted221/0/0 with five immutable copies `/tmp/rustpy-quit-ipc-final-binaries/pins.json`, independent `/tmp/rustpy-quit-ipc-independent/replay.metadata.json`. It retains FULL ExpectedWindow including WelcomeNone, explicit Prepare/Poll/Abort/Commit, complete token/UIguard cohort certificate, exact consumption/authentication and absolute per-chunk deadlines. Receipt durability must be verified by Store inside actual UI Commit; ACK/queue/EOF never approves Quit. Additive explicit Open Busy repair59d49c06 `/tmp/rustpy-incoming-open-rejection` is source-approved with three meaningful TCP fixtures, runtime pending; rejection returns error without success ACK/Closed and is not retried. No complete global coordinator yet.
- Guarded Store **f393b08dd923c7db9dc7b6aa65a5ece8695069f4** `/tmp/rustpy-guarded-quit-store` independently source/runtime accepted123/0/0, strict Clippy/fmt and separate Windows GNU all-target typecheck (no Windows runtime). `/tmp/rustpy-guarded-quit-store-accessor-proof/metadata.json` and `/tmp/rustpy-guarded-quit-store-accessor-independent/replay.metadata.json` retain all tracked pins/seven immutable copies/full logs. Atomic same-file publication binds tx/ordered complete owner/endpoint/UIguard cohort/checkpoint/retirement, supports exact idempotence and private checked verification; directory sync failure after replacement is typed uncertain committed outcome, never Abort permission. Nonblocking/nofollow regular-FD/inode checks close FIFO/symlink finding. Initial44eb119/1 net-zero tombstone retry failure is preserved beforeb85 predicate repair120; accessor adds three checked historical-certificate fixtures, explicitly not Commit authorization. All old assertions unchanged.
- Admission service cleanf32cf2a `/tmp/rustpy-window-admission` independently source/runtime accepted at bounded service scope: author95964 **266/0/0** (CLI150/settings116), fmt/strict settings+CLI all-target Clippy. Seven exact copies `/tmp/rustpy-window-admission-final-binaries/pins.json`. Original22332 and9327 stopped before runtime with narrow namespace/borrow/owned-QuitPlan fixture compile errors, preserved separately. First independent replay **265/1/0** failed an existing second launch after dropping its server; cause **unknown**. Nine new admission fixtures passed both runs. Authorized fresh same-immutable full replay **266/0/0** accepted, exact pre/post source/copy pins and closed actors; `/tmp/rustpy-window-admission-independent-repeat/replay.metadata.json`. Shared/exclusive OS admission, fresh authenticated historical-certificate recovery and no checkpoint mutation are implemented; actual caller wiring and new Windows lock typechecking remain pending. Separate Windows GNU CLI all-target typecheck55478 also closed0 on frozenf32, exact1,565 source/native-copy pins unchanged; `/tmp/rustpy-window-admission-windows-check.metadata.json` (no Windows runtime claim). Historical target is now owner-probe author-exclusive.
- Staged Quit UI1bfcf814 `/tmp/rustpy-quit-ui` independently source/runtime accepted **723/0/1ignore** (UI721+i18n2); strict UI Clippy/fmt/build. Author54853 and independent55598 closed0, immutable allsource archive and copies `/tmp/rustpy-quit-ui-author-gate-5/metadata.json`, `/tmp/rustpy-quit-ui-1bfc-independent/metadata.json`. Actual causal10623 against unchanged6c failed allthree current-domain/raw-revision/debug watches/Settings task-owner regressions (nine existing passed); earlier17932 moved-app caveat and43845 causal failures remain preserved. The two bounded candidate findings are FIXED: current observational domains and stable Setup/CommandTask owner consent/cancellation only after privately verified Commit. Source-only followup9e4ee051 adds five deferred-intent fields and readiness-only discarded Notebook comparisons BEFORE workspace write; independently source approved. Fresh author32202 closed0 at9e4: fmt/strict UI Clippy/full724/0/1ignore (UI722+i18n2)/desktop build. Independent final69841 also passed724/0/1, exact1,562 source/archive/copy hashes unchanged, `/tmp/rustpy-quit-ui-final-independent/metadata.json`. Insight3 lease released after copies; inactive incremental compiler cache reclaimed only after authoritative no-actor scan, recovering7.29GiB while all immutable evidence remained pinned; `/tmp/rustpy-inactive-incremental-reclaim-20261012.json`. No whole global Quit or native multiwindow acceptance.
- Root lifecycle bridge `/tmp/rustpy-window-lifecycle-bridge`: Welcome constructor1af2108 source approved; fixture privacy error81824 is separately preserved, fixture-only334ea6c moves exact tests into app scope. Actual unchanged-production causal26585 **five passed/two failed**, including actual owned-child Welcome check passed: changed workspace and removed root still installed. Exact source/log/exe `/tmp/rustpy-startup-preflight-red-fixture-retry/metadata.json` (SHA2ac84f88...). Repair clean4a0dcb3 independently source approved: held directory identity, read-only lease owner/inode validation, strict workspace revision after acquire and before install, bounded immutable model snapshot parsed from held workspace, explicit missing/present/raw revision, all before project startup workers. New tests cover same-path replacement, new equivalent metadata and replaced lease without disturbing its competitor. Actual focused repair24730 and independent copied replay28916 both closed0 at exact4a: **10/0/0**, 713 filtered (bounded startup tests only); `/tmp/rustpy-startup-preflight-independent/outcomes.json`. Independent all1,564 source/archive/binary pins unchanged; author executable SHA0ac129d5fbbe630fe0fa865b07d6e5521dfdb5f76482398d7ef4ef8a05ffee12. Full affected UI/settings/project and connected launch gates remain required. Full Restore/admission/owner/coordinated Quit caller integration remains unfinished. All1,564 tracked repair sources archived `/tmp/rustpy-startup-preflight-repair/source-archive.json`.
- Explicit Open Busy repair59d49c06 independently source/runtime accepted: author50359 fmt/strict CLI Clippy and **144/0/0**, independent80352 **144/0/0**, unchanged pins and closed actors; `/tmp/rustpy-incoming-open-rejection-final-evidence.json`, `/tmp/rustpy-incoming-open-rejection-independent/metadata.json`. Actual immutable CLI SHA1cbb5a0d6caf79d77cbc6a96d0736ec7ef4ffcfbb4ec7254c9eff1c35e4b9137. OPEN rejection returns explicit error, no success ACK/Closed and no retry; expired reply does not create WaitHandle. Global shell wiring remains pending.
- Next foundation source audit confirms navigation bar has no renderer/action (setting controls disabled), persistent bottom/right tool stripes missing, and status selection counts UTF-8 bytes while labeling chars (`🙂` reports4). Source-only audit at exacta078; no native gap proof or completed roadmap marks. Wider toolbar/title/status customization and geometry remain partial. All18 named subsystem libraries exist, launcher roadmap path correction pending; architecture existence does not establish subsystem feature completeness.
- **The Unicode status finding is now FIXED at bounded, unmerged scope.** Actual managed-UI/Unicode/startup snapshot13f20525 passed full affected928/0/1ignore author11302 and independent66961, all14 copied executables and tracked source pins unchanged. Its separate strict gate43125 stopped on unused startup helpers before tests; the runtime run does not make that strict gate green. New owner-adapter and tracked-reply findings are independently repaired below. All291 roadmap rows remain in scope; whole Restore/global Quit integration is not accepted.
- Root lifecycle integration frozen `ca9e2d9776f0acccc0dc1cb65d956050244a6fdb` wires actual startup preflight, admission, retained owner lifetime, Restore worker, guarded OPEN rejection and managed global Quit. Third gate94705 **closed0**: fmt, strict locked workspace all-target Clippy, affected CLI/project/settings/UI **1,115 passed /zero failed /one existing ignore /15 targets**, actual desktop build; independent actual copied replay also1,115/0/1, all1,574 source pins unchanged. `/tmp/rustpy-connected-lifecycle-author-gate-3/metadata.json` and `/tmp/rustpy-affected-independent-sol-uk2egsdf/metadata.json`; launcher SHA1172516224a1838fe75642aea8bf8b288f22885b8673a2d4647d5b328c7d9f4b. Seven actual stdio checks pass. Prior compile-only typed-set/unused-accessor failures remain preserved. **Native Restore fails:** actual Xvfb cohort of two projects and two distinct Welcome windows completed File Exit with each real Continue consent and all four original exit statuses0 before cleanup; full four-owner guarded checkpoint is independently verified. Ordinary zero-argument Restore returns only three owners, dropping the second Welcome. `/tmp/rustpy-connected-lifecycle-native-quit-confirmed`; collection0 is not feature acceptance. Immediate planner cause is deduplication of distinct `None` project owners; separate bounded scheduler source defect abandons never-submitted plans after its first deadline. Fixture-only `f2b2f4b` causal CLI gate is compiling after separately preserved fmt-only failure; no runtime RED established yet. First native fixture timed out; diagnostic capture shows normal pending Quit consent, so no production Quit failure is inferred from that timeout. No Main integration merge, full connected workspace test suite or complete normal-close/dirty-Cancel/native acceptance yet.
- Restore causal frozenf2b2f4b CLI gate56177 **closed101:169 passed/two failed/zero ignored**, intended planner3vs4 Welcome owner and bounded launchlog1vs3; fmt-only failure separately retained. Source-reviewed1f54f14/8f7cb7f repair distinct None owners and resumable cursor/durableUnknown/no retries with fresh exact primary/membership; original restore fixtures unchanged except explicit new causal driver migration at unchanged deadline. Root schedulerd6cacf and followup2d970f3 resume unsubmitted work and retain GUI IPC during pending-child polling. First combinedd6 gate2433 **closed101**: fmt/strict workspace Clippy0, affected **1,118 passed/one failed/one existing ignore/15 targets**; all new restore tests pass, unchanged clone fixture fails its Git-self-cleanup assertion; **desktop build not executed**. Independent actual copied unfiltered replay **1,119/0/1**, all15 processes closed0; exact failed clone standalone20/20 also pass. These do not erase original failure or prove its cause. `/tmp/rustpy-resumable-restore-author-gate/metadata.json` and `/tmp/rustpy-restore-independent-sol-apg8h2hb/{metadata,clone20-metadata}.json`. Source review confirms the fixture asserted before actual IDE fallback cleanup; independently reviewed fixture-onlycdd8684 invokes the same production fallback as Cancel and preserves final directory absence, abandoned-clone and ownership assertions. Git inconsistent self-cleanup cause remains UNKNOWN; no production repair claimed. Exact final `cdd8684e1c193f13d29530afe7b48ff6536178ee` gate18750 closed0: formatting, strict locked workspace all-target Clippy, unfiltered/default-parallel workspace all-target tests **2,984 passed /zero failed /17 ignored /93 actual Cargo targets**, and desktop build. This command excludes doctests; target totals exclude nested child summaries. All1,574 tracked pins and16 original/copied artifacts match; `/tmp/rustpy-resumable-restore-final-gate/{metadata,root-acceptance-audit}.json`. Independent final affected replay passes **1,119/0/1** across15 copied processes with unchanged source/author/independent pins, `/tmp/rustpy-restore-final-independent-sol-sjib0p84/metadata.json`. Seven final-launcher stdio checks pass, `/tmp/rustpy-final-cdd-stdio/metadata.json`; launcher SHA8ca13202958ae1aa7ca2f1e7276a06b3a0dbce4fa58697e3ad4c47bac359c6fc. Both Restore findings are now FIXED at independently reviewed, runtime/native accepted unmerged scope; full feature integration remains pending. Actual57-step native62252 closed1 at step40: original A status124 from unchanged smoke120s timeout. Independent captures/snapshots prove normal PID/XID-bound WM_DELETE followed by focused Exit/Return and original B0, retiring only B; global Cancel preserves exact session/registry/checkpoint and visible project A. Full Quit/Restore was not reached; no consent-bypass production bug is established. `/tmp/rustpy-final-cdd-native-run-1/{collection-status.json,evidence/evidence.json}` preserves failure and complete owned cleanup. Fresh shorter36-step case26989 closed0 at `/tmp/rustpy-final-cdd-native-quit-restore-run-1`: four original processes exited0; zero-argument Restore installs both projects and both distinct Welcome owners. All88 durable checks pass, including exact ordered cohort/certificate/BLAKE3, generation0→1→2, journal/registry/live ownership and four captured PIDs. Root and independent review inspected captures and process provenance; `/tmp/rustpy-final-cdd-native-quit-restore-run-1/{root-acceptance,semantic-review-native-helpers,assertion-report}.json`. Independent typed payload digest298f74da74fe76f36b76d7ae4fd1a7646fffdd8e0ad0d02be0668f0fba518a79 matches. Collection report/standalone assertion passed=false remain preserved; root acceptance is explicitly only guarded Quit/ordinary Restore, not complete feature acceptance. Dirty-document, staged-discard/Cancel, notebook and --wait acceptance remain required; `/tmp/rustpy-final-cdd-native-preparation/dirty-notebook-wait-acceptance.md`. Helper SHA8e947c054683e12a269fb297d39d6e7ce35a246ea40fe6268ee3e9edbdc147b4 is independently reviewed; collection is never whole-feature acceptance. Inactive cache cleanup retains all15 immutable original-author copies and independent copies; `/tmp/rustpy-restore-failed-gate-inactive-incremental-reclaim.json` revalidated30 original/copied artifacts before deleting only5.94GB incremental. Later inactive af8 compiler retirement deletes only four exact cache paths/hardlinks and646MB incremental after verifying retained three immutable stripe author copies; no active compiler actors, `/tmp/rustpy-stripes-inactive-compiler-artifact-retirement.json`.
- Navigation bar module/root action wiring is isolated on `/tmp/rustpy-tool-stripes-sol`: Roota136fdb exports/render-after-toolbar, default Alt+Home action, keyboard ownership priority, View/Settings controls. Author module adds breadcrumbs/children/siblings/file opening/keyboard and pointer fixtures; one-shot reveal5891a6d and registered focus widget531a07f are independently source reviewed. Real-editor fixture604e7eb checks idle focus and ordinary/modified key ownership. First causal gate91707 closed1 before runtime: obsolete MouseWheel/RawInput egui fixture APIs; no causal RED established. Independently reviewed fixture-only49e70e4 adds required wheel phase and modifier-change events with assertions/deadlines/production unchanged. Fresh pre-repair snapshot60e74b4 contains only that fixture correction; actual causal gate23279 closed0 with intended cargo101 runtime failure: 0passed/1failed/730filtered at the unchanged end_pass registration assertion. Source pins and actual original/copied UI executable match, `/tmp/rustpy-navigation-red-gate-evidence-2/{metadata,root-causal-audit}.json`. Final49e70e4 GREEN gate41420 closed1: actual UI cargo101,729passed/one failed/one ignored at unchanged manual-wheel offset assertion (0); fmt and strict UI Clippy passed, i18n/build never ran. Original/copy executable and all source pins verified before cache reuse, `/tmp/rustpy-navigation-green-gate-evidence-2/root-failed-runtime-audit.json`. Cause remains unresolved; fixture-only84bef9e adds pointer-layer/wheel-consumption diagnostics without changing assertions/timing/production. Native acceptance remains pending. All earlier failure source/logs are retained; no Main merge or complete layout claim.
- Persistent left/right/bottom tool stripes frozen `25df23a1b5d129e96043962164c6dd97738dd4a9` independently source approved: normal chrome reserves all three stripes before every dock, existing actions retain focus/safe-mode semantics, all19 bottom tools accessible. Scoped UI strict Clippy/fmt and actual runtime/build closed0; author and independent copied UI/i18n replays each **721 passed /zero failed /one existing ignore**, all1,562 source pins unchanged. `/tmp/rustpy-tool-stripes-runtime-gate/metadata.json` and `/tmp/rustpy-stripes-independent-sol-e3zniarm/metadata.json`. No stripe native acceptance/full workspace integration/Main merge yet; navigation bar remains absent and layout roadmap partial.
- Managed Quit UI13f20525 and Unicode helperbc45018 independently pass928 affected tests (one existing ignore); `/tmp/rustpy-quit-managed-runtime-gate/metadata.json` and `/tmp/rustpy-quit-managed-independent/metadata.json`. Global CLI coordinator697eeff independently passes291/0/0 across eight immutable executables; `/tmp/rustpy-global-quit-coordinator-independent/replay.metadata.json`. Its first163/1 admission fixture failure remains cause UNKNOWN; explicit unlock/duplicated-handle fixture does not prove its original cause. Root integrates accepted fixture only asdf98d34. All agents use GPT-6.1-sol, overriding the attachment Opus instruction.
- Dirty-Cancel native run1 session80248 closed0 collection and strict1685 ownership/source/disk/state checks, but **semantic acceptance failed**: the expected full uppercase marker went into Search Everywhere; after Escape only the leading `#` dirty edit remains. The actual Save/Don’t Save/Cancel modal and retained dirty tab are visible, disk/original token/checkpoint/registry unchanged. `/tmp/rustpy-final-cdd-native-dirty-cancel-run-1/{assertion-report,semantic-review-native-helpers,collection-status}.json`. Original expectation and captures remain unchanged. Independent source review finds Double Shift does not invalidate on intervening typing; exact native event trace remains UNKNOWN. Independent source-reviewed fixture-only1720007 adds six real-editor cases on disjoint `/tmp/rustpy-clean-shift-search`; production untouched at causal snapshot016d08b5. Actual Root12174 closed0 collection with cargo101, exactly six tests: clean349ms and350/351deadline pass, four uppercase/Text/key/editorClick cases fail their unchanged search-closed assertion (2/4/0,764filtered). All1,575 source pins and actual original/copied UI binary verified before cache reuse; `/tmp/rustpy-clean-shift-red-gate/root-causal-audit.json`. Ordered clean-tap repair is now being authored in a disjoint helper; no repair/runtime acceptance yet. Fresh22-step dirty-Cancel run2 completed0; actual strictchecker0/all1685 and Root/independent review of all six native captures confirm full lowercase/spaces marker remains dirty after Escape, unchanged original disk/session/registry and same live actor before teardown. `/tmp/rustpy-final-cdd-native-dirty-cancel-run-2/{root-acceptance,semantic-review-native-helpers}.json`. This accepts Dirty Cancel only and preserves run1 failure. Wider dirty Save/Discard/staged-discard/Cancel, Notebook and --wait remain required.
- **Model policy: GPT-6.1-sol only**, including subagents, overriding attachment Opus. About six active agents including root; disjoint components, no nested delegation. GUI only actual/byte-identical scripts/smoke.sh under Xvfb. All replays use actual closed PIPE, display unset, owned configs, immutable copied artifacts and pre/post pins. Never knowingly inspect/change polluted regular `/dev/null`. Accepted narrow RUSTC_WRAPPER `/tmp/rustpy-workspace-main-rustc-wrapper.py` only supplies closed anonymous stdin for standalone compiler `-` probes, exact unchanged argv/exec; original independent proof `/tmp/rustpy-editor-session-wrapper-independent/`. Root/published gates use it. No push without fresh strict workspace Clippy and touched/full test evidence. Goal remains active.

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

- Fresh separate native Dirty Save and Dirty Discard cases each completed21 steps with original application exit0 before cleanup. Actual strictcheckers each0/all1696; Root and independent review of all five captures verify complete marker, actual chosen Save/Don’t Save consent, exact saved/original disk bytes and complete singleton guarded checkpoint/BLAKE3/retirement. `/tmp/rustpy-final-cdd-native-dirty-{save,discard}-run-1/{root-acceptance,semantic-review-native-helpers}.json`. This accepts only each single-document decision. Staged discard then Cancel, Notebook, --wait and whole lifecycle/Main integration remain pending.
