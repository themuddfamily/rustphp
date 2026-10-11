# Review backlog

- FIXED (reviewed configured-cache filter; merged `8b0978c`, combined full main gates passed) — Application-owned generated stub events invalidate LSP requests: root gate `98667` on `8115a50` passed workspace Clippy but full tests had 2,651 passed, one failed, 17 ignored across 120 targets. The unchanged `definition_crosses_files_and_reaches_stdlib_stubs` request received ContentModified for TypeDefinition. Configured bundled StubDir was inside the watched workspace; lazy materialization generates relevant `.pyi` events that advance the server epoch. This source path explains a possible race; forty-three standalone compiled repetitions passed, so deterministic replay of the original failure is not claimed. Repair `b237c1c` filters only the configured application-owned generated cache, preserving project and editable user-stub invalidation plus mixed-event batches. Corrected deterministic actual Server regression compiled and failed at epoch 2 versus 1 before production; initial queued-only exploratory pass is excluded. Final 60 LSP tests and strict Clippy passed; independent source and exact-binary review accepted the repair with all 56 originals unchanged. Initial independent commands incorrectly used the polluted regular /dev/null despite reporting a closed stdin pipe; those operational claims are excluded. The corrected actual closed-pipe run passed all 60 tests with unchanged source/binary pins; full stdout/stderr and command metadata are under `/tmp/foundation-lsp-cache-review/independent-closed-pipe.*`. Cache-fixed main `c4f9000` gate `94185` passed workspace Clippy, all 2,656 tests (17 ignored), build and four stdio checks; evidence `/tmp/rustpy-cache-fixed-main-evidence.json`. A final publication gate also includes the subsequent shared-position integration. Preserve `/tmp/rustpy-marker-main-tests.log`; do not hide this failure by serializing tests or weakening request assertions.

Findings of the adversarial reviews that were still open when the parallel work was stopped
(2026-10-10). Some were fixed by follow-up work that was merged without a completed review;
check each before relying on it. The newest finding lists come first.

Verified on 2026-10-10 after the merges (the stopped follow-ups had fixed these): the analysis-database deadlock, stale Alt+Enter quick fixes (`current_quick_fixes`), UI-thread usage searches waiting behind background jobs (a separate scan pool), the large-file reload bypass, overlapping git operations per repository, rendered docstrings going stale after a reload (`Document::reset` bumps the version and keeps read-only), debugger hover evaluating calls (hover never evaluates calls; Quick Evaluate does), breakpoints moving after edits during a debug session, code insight 2's exponential inference, `# noqa` placement inside strings or after a backslash, keyword-argument completion inside nested brackets, and PyDeprecation on imports of overloaded functions. Fixed afterwards: Rename refuses when an affected editor is read-only (nothing is half-applied), and links in rendered docs open through the IDE (web and mail links only). Also verified: PyTypeChecker no longer reports names narrowed by a guard (regression test added), helper processes are recognised by start time before SIGKILL (no stale PIDs), and the breakpoint popup applies a condition only when its field is left, Done is pressed or the popup closes. Typing into a read-only library file now says why nothing happens.

## New integration findings (2026-10-11)

- FIXED (independently reviewed encoding baseline `1a5d6c0`, integrated) — Convert→Undo→Save decoded the verified disk baseline using the undo-restored editor codec. Python UTF8→Latin1 conversion then Undo correctly removed the cookie but ordinary Save failed with a cookie conflict; generic reverse conversion could falsely classify unchanged non-ASCII lines and strip their spaces. The baseline now uses its last written/explicitly selected codec with automatic/BOM policy and visible unknown-key errors preserved. Actual Xvfb failure and focused RED are retained; two additive regressions, 825 affected tests, independent full UI replay and fresh root/independent exact-byte Xvfb acceptance passed. This bounded repair does not claim entire formatter/import/notebook/late-write Save atomicity.

- FIXED (reviewed eager original-line ownership and collision preservation; merged `1ae0c2e`) — Line markers after newline joining: causal baseline `24390` compiled and failed both actual adapter regressions on candidate `4f591c3`. Document-owned eager spans now preserve original ownership across every accepted batch, joins/replacements, cumulative edits, Undo/Redo, retained branches and explicit rollback. Fifteen new backend tests cover body-only/whole-line/blank/final deletion, first replacement-row ownership and operation-sensitive separate insertion; all 66 original tests remain unchanged. Hidden joined owners retain distinct breakpoint/bookmark properties; explicit published-row deletion retires all owners. Twenty actual adapter tests and eleven fold tests pass. Candidate `c63ca84` gate `89489` passed workspace Clippy, 725 affected tests, build and four stdio checks. Root four fresh Xvfb checks and independent five fresh split/fold checks passed exact bytes, property checks and inspected captures. Evidence `/tmp/rustpy-marker-line-repaired-evidence.json`, `/tmp/rustpy-marker-line-native/outcomes.json`, `/tmp/rustpy-marker-union-client-review/outcomes.json`; preserve the original failing runtime log and compilation-only setup failure separately. Cache-fixed combined main `c4f9000` passed Clippy, full 2,656 tests, build and stdio; final publication also covers the subsequent shared-position integration.

- FIXED (reviewed save-policy preflight `632e254`, integrated; combined Clippy/full tests passed) — Save cleanup before encoding validation: actual UI save applies trailing-whitespace/final-newline/line-ending policy before final encoding validation. An unrepresentable Latin-1 edit can therefore fail saving after mutating the document and undo state. Existing failure regression has no eligible whitespace and already ends in a newline. Required regression includes both cleanup operations and asserts text, carets, version/history, format, disk and revision preservation. Preflight now validates the exact proposed cleanup text and effective encoding/line ending before live mutations. Author affected Clippy and 663 tests passed; independent correct-package-directory/default-parallelism run passed all 611 UI tests, and corrected Xvfb before-save/one-Undo probes preserved exact disk bytes and format. Optional earlier formatter/import-on-save commands remain a separate existing behavior, outside this bounded policy repair.
- FIXED (reviewed physical-line mapping `1a06b75`, integrated; combined Clippy/full tests passed) — Raw REPL lone-CR completion coordinates: DAP `ColumnEncoding::position` and `source_line` split only LF, while pasted multiline REPL text can contain lone CR and debugpy’s completer uses physical `splitlines()`. `x=1\ritems.app` at EOF is sent as line 1 instead of line 2. Repair preserves scalar debugpy columns and existing Unicode/CRLF behavior while covering raw completion requests. Actual before-fix debugpy failure reproduced; author and independent 40/40 tests passed, including actual CR/mixed-Unicode completion contexts. Existing test bodies are byte-preserved; the new test follows existing optional-debugpy setup, and all local contexts executed with installed debugpy.

- FIXED (reviewed same-process live-port lease; combined main Clippy/full tests passed) — Concurrent debugger launch ownership: full shared-diagnostics union gate `47772` ended with 2,568 passed, one failed, 17 ignored. The unchanged exception-column test received `Failed("Server[pid=1507429] is already being debugged.")`. Existing `free_port` releases its listener before debugpy binds, and an independent 1,000-allocation baseline probe reoffered 37 released ports. These observations support the crossed-session diagnosis without proving the failed pair's exact port trace. Repair `b7fae0747fb1cd1e94bf2509e47d3c6cf9ebe563` is integrated after independent source review and an exact-binary 38/38 test run, including four concurrent actual debugpy sessions with distinct ports/PIDs and correct markers/frame paths. All 32 original test bodies/assertions are byte-identical. Allocation/conflict/failure/stop/Drop lifecycle tests passed. Author strict affected all-target Clippy passed. Root combined main `4155108` gate `71599` passed workspace all-target Clippy, all 2,580 tests (17 ignored), build and four stdio checks. A subsequent test-only fixture repair retained physical socket ownership to avoid assuming released OS ports stay available; independent 38/38 execution and 300 author fixture repetitions passed. Evidence: `/tmp/rustpy-debug-port-concurrent-proof.log` and `/tmp/rustpy-debug-port-tests.log`. Preserve the failure log `/tmp/rustpy-analysis-service-union-tests.log`; do not serialize tests, weaken the column assertion or call the failed full gate successful. A process-local lease addresses RustPy's concurrent sessions; an unrelated external process can still race the OS handoff and that limitation must remain explicit.

## Core infrastructure: task manager, background analysis, Power Save Mode, indexing UI, large-file mode, freeze detector

State: all original findings resolved on 2026-10-11. Shared Git reservations
`5607192` passed root independent review and merged as `abd5975`. All three job
owners and synchronous mutations share the canonical common Git directory;
linked worktrees are serialized and distinct repositories remain independent.
Cancellation retains reservations through process cleanup. Editor saves refuse
with feedback while keeping dirty edits. Configured Git is used by legacy,
workflow and console commands. Rebuilt-binary Xvfb delayed-wrapper checks covered
refused overlap, dispatch after completion, unsaved-buffer preservation and
available Cancel controls (`/tmp/rustpy-core-git-audit/`). Integrated workspace
clippy, VCS/UI tests (618 passed, one ignored), and combined binary build passed.

- FIXED (lock released before nested database lookup): original finding: CRITICAL: the analysis database can deadlock and hang the whole IDE for good, losing unsaved work. Where: crates/rustpy-semantic/src/db.rs:568-569. Cause: in insert_virtual, `if let Some(id) = self.files.read().by_path.get(&path) { return self.file(*id); }` keeps the parking_lot read guard alive while file() (db.rs:422) takes the read lock again. parking_lot blocks that second read once a writer is queued (load() at db.rs:510, set_file_text). On main the database was only used on the UI thread, so this could not happen. This branch adds a hidden analysis thread and rayon project scans that rea…
- FIXED (document-version guard; Power Save clears cached fixes): original finding: HIGH: Alt+Enter can apply stale quick fixes and corrupt the user's code. Where: crates/rustpy-ui/src/app.rs:3391-3404. open_intentions offers tab.state.quick_fixes without checking semantic_version == doc.version(), and apply_text_edits clamps the old ranges and applies them. crates/rustpy-ui/src/app/background.rs:362-375 (set_power_save_mode) clears inlay hints but not quick_fixes, and Power Save Mode never re-analyses, so the old fixes stay forever. Repro (smoke with real key input): a.py = 'import os\nimport sys\nprint(sys.argv)\n'. Wait for analysis; Ctrl+Shift+A, 'Power Save Mode', Enter;…
- FIXED (separate background scan pool): original finding: HIGH: new UI freezes, because UI-thread usage searches now share rayon's global pool with long background jobs. Where: crates/rustpy-semantic/src/usages.rs:595. find_usages now runs on rayon's global pool but is still called synchronously on the UI thread by: Show Usages (navigation.rs:391); Ctrl+B or Ctrl+Click on a declaration (app.rs:1752 calls show_usages_at); Call Hierarchy (hierarchy.rs:297); Safe Delete (refactor.rs:1768); Change Signature (calls.rs:103). Project Errors (inspections.rs:263), background Find Usages and Rename, and Find in Files fill that same pool. Rayon workers finish t…
- FIXED IN SOURCE (large-file reload paths preserve placeholders): original finding: MEDIUM: large-file mode is bypassed when the file changes on disk or after a git pull. Where: crates/rustpy-ui/src/app.rs:1254-1287 (reconcile_external_changes) and app.rs:748-761 (reload_changed_files, which runs after every Pull). Both read and decode every open tab's file on the UI thread and call reload_from_bytes on the unmodified placeholder that open_large_file created. Repro (smoke): a project containing logs/app.log of 150 MB; open it so the banner shows; append one line from outside. Result: 'UI freeze: a frame took 4442 ms' and the status 'Reloaded .../app.log (changed on disk)', wh…
- FIXED (shared reservations cover every Git job owner and local mutations): original finding: LOW: git operations can now overlap in one repository. Where: crates/rustpy-ui/src/app/background.rs:677. git_in_background only refuses a second run of the same operation. Fetch and Pull now both run in the background (before, they ran one at a time on the UI thread), so the Git panel's Fetch and Pull, or Update Project plus Fetch, can run at once and fail on git locks (index.lock, 'cannot lock ref'). Pull also no longer blocks the UI, so saves and commits can race with `git pull --ff-only` writing the working tree. Suggest one git job per repository at a time.
- FIXED (process identity checked before signalling): original finding: LOW: crates/rustpy-core/src/process.rs:92 (terminate) sends SIGKILL to helper PIDs collected before the SIGTERM, even after the main child has exited. A helper that already exited and was reaped may have had its PID reused, so an unrelated process of the user could be killed. The chance is small, but this is signalling by stale PID; check each PID before the SIGKILL (for example its start time) or kill a dedicated process group.
- RESOLVED (historical branch conflict already integrated): original finding: LOW (integration): the branch no longer merges cleanly into current main. `git merge-tree main worktree-wf_1af71fd6-bc5-1` conflicts in crates/rustpy-ui/src/app.rs at two places: the IdeApp struct initializer (around line 516) and save_tab's read-only guard (around line 3657), which main has since fixed on its own with `tab.image.is_some() || is_read_only()` plus mark_saved(). It needs another merge. For the record, the review found no other faults. Clippy --workspace --all-targets -D warnings is clean. Tests pass for core (26), search (6), semantic (223), settings (26), ui (224) and vcs (20).…


## Rendered documentation comments and reader mode

State: all original findings resolved on 2026-10-11. Reader repairs `8e22478`
were independently reviewed and merged as `486ca1e`. Persistent library protection
is independent of reader rendering; rendered docstrings override default folding.
Rebuilt-binary Xvfb checks exercised protected-library feedback, external reload,
the settings opt-out, saving and reopening editable library sources. Evidence is
under `/tmp/rustpy-docs-smoke/`; integrated workspace clippy and settings/UI tests
passed (593 passed, one ignored). Browser launch remains source-reviewed only.

- FIXED (reset advances the document version): original finding: Stale rendered docstrings hide real code after a file changes on disk. Document::reset (crates/rustpy-text/src/document.rs:335) rebuilds the document, which sets the version back to 0. doc_render::regions() (crates/rustpy-ui/src/editor/doc_render.rs:98-101) caches by version only, so a file that was opened and never edited keeps the OLD regions after any reload: reconcile_external_changes, reload_tab_from_disk, reload_changed_files (app.rs:740/1277/1290). REPRO: turn on Render documentation comments, open an unedited app.py, then change it on disk (git pull; I inserted 6 comment lines and chan…
- FIXED (read-only target preflight prevents partial rename): original finding: Rename is half-applied but reported as successful. Library tabs now open read-only (app.rs:697). rename_everywhere writes closed files to disk (app/refactor_ui.rs:161) and applies edits to open tabs (refactor_ui.rs:157) without checking is_read_only. The refused edit is only logged (editor/state.rs:401). REPRO: project with a .venv whose site-packages has libdemo/__init__.py defining f; main.py calls libdemo.f(1). Open libdemo/__init__.py (e.g. by Ctrl+click), switch to main.py, press Shift+F6 on f and rename. The status says "Renamed 2 occurrence(s) to 'fg2'": main.py now calls libdemo.fg2 bu…
- FIXED IN SOURCE (IDE URL event uses the platform opener and whitelist): original finding: Links in rendered docs never open, so the claim 'Links open in the browser' is false. view.rs:1082 calls ctx.open_url, but Cargo.toml:76 builds eframe with default-features=false and without the 'links' feature, and webbrowser is not in Cargo.lock. egui-winit only logs `Cannot open url - feature "links" not enabled.` REPRO: open any site-packages .py file whose module docstring contains https://example.org/guide and click the underlined link: nothing opens and the log shows that warning (smoke run2). The hover tooltip does work. The app already opens URLs via xdg-open/open/cmd (app.rs:4299, 43…
- FIXED (reset preserves read-only state): original finding: Reload drops a library file's read-only lock and reader mode. The same Document::reset (document.rs:335) sets read_only back to false, and lock_library_file only runs in apply_interpreter_paths. REPRO: open site-packages/libdemo/__init__.py (shows read-only and reader mode), then File › Reload from Disk, or any external change, git checkout/pull, or Synchronize. The 'read-only' label disappears, docstrings show as source, and typing changes the library buffer: the tab shows *__init__.py and the line reads 'return xabc' (smoke run3).
- FIXED (bounded block and inline nesting): original finding: Crash on crafted docstrings. Nesting depth is a u8 and is incremented with `depth + 1` at doc_blocks.rs:386 (indented block), 428 (block quote), 436 (<Tip>) and 591 (admonition); it overflows at 256 levels and panics in dev builds, which scripts/smoke.sh uses. REPRO: a site-packages .py whose docstring has one line of 300 '> ' markers. Opening it (reader mode renders by default) kills the IDE with 'panicked at crates/rustpy-semantic/src/doc_blocks.rs:428:70: attempt to add with overflow', exit 101 (smoke run4). 300 '<Tip>' lines or a 300-step indentation staircase do the same. Release builds w…
- FIXED (cached backwards markup lookup; crafted-input regressions): original finding: Quadratic inline-markup scan freezes the UI. markup_end (doc_blocks.rs:1027) rescans to the end of the paragraph for every `*` / `**` opener with no valid closer. A paragraph of '*a ' repeated 5,000 times (15 KB) takes 1.1 s, and 20,000 times (60 KB) takes 13 s in release (46 s in dev). It runs on the UI thread, and docstrings near the view are laid out whatever the 6 ms budget (view.rs:1475). Real docstrings are fine (worst 37 ms over 123k literals), so only a crafted library file freezes the IDE when opened.
- FIXED (persistent protection preference, feedback and per-file override): original finding: Library sources are always read-only, with no feedback and no opt-out. app.rs:695-697 makes every library .py read-only regardless of Settings › Editor › Reader Mode 'Use reader mode…'. Keystrokes are dropped silently: only log::warn at editor/state.rs:401, with no status message or 'edit anyway?' prompt. The only way to edit is clicking the small status-bar 'read-only' label, again each time the file is reopened. REPRO: Ctrl+click into a stdlib or site-packages function and type; nothing happens and nothing says why (smoke run2). Patching a library while debugging worked before this branch. A…
- FIXED (unknown directives preserve their bodies): original finding: Rendered docs silently drop directive content. directive() ends with `_ => {}` (doc_blocks.rs:615), which discards the whole body of every directive it doesn't handle. Measured over local stdlib and dist-packages: autosummary (290 occurrences, about 8.6k words, the numpy/scipy API listings), plot (130, example code), autoclass, dialect, legacy (sqlalchemy/scipy prose), testoutput (56), container, list-table, glossary, attribute. Examples: the scipy/signal/__init__.py module docstring renders without 92% of its words, and the `.. container:: topic` prose in sqlalchemy/dialects/postgresql/hstore…
- RESOLVED (historical merge already integrated): original finding: Merge risk. The branch is based on 08487b7, about 20 commits behind main, and git merge-tree shows conflicts in 6 files: actions.rs, app.rs, app/settings_ui.rs, editor/mod.rs, editor/state.rs and editor/view.rs. main already has the same sticky-lines probe clamp, so the 'unrelated crash fix' is a duplicate. main also rewrote the primary-click/drag block (a drag now starts at the press origin) that the doc-click, link and gutter code hooks into (view.rs around lines 1079-1100), so the doc_hit/pos_from_pointer handling must be re-merged carefully and re-tested.
- FIXED (rendering unfolds docs and overrides default docstring folds): original finding: Minor. With 'fold docstrings by default' on, multi-line docstrings stay folded instead of rendering, in reader mode too: shown_regions skips folded docstrings (doc_render.rs:245) and apply_default_folds also runs for library files. Reader mode then shows `"""Add numbers...."""` placeholders instead of rendered docs (smoke run13).


## Debugger 2: inline values, breakpoint properties, hover evaluation, threads

State: all original findings resolved on 2026-10-11. Cached-hover and multiline
scope repairs `18ced60` passed independent review and merged as `31e69a1`.
Passive hover sends neither evaluate nor variable-expansion requests; explicit
Quick Evaluate remains available. Popup state isolates session, stop, thread and
frame. Real debugpy tests and native Xvfb screenshots verify unchanged side-effect
counters during passive hover, explicit property evaluation, and excluded nested
scope annotations. Evidence is under `/tmp/rustpy-debugger-smoke/`. Integrated
workspace clippy and UI/debug tests passed (578 passed, one ignored).

- FIXED (passive hover reads cached values; evaluation and expansion are explicit): original finding: [HIGH, confirmed in the real app] Resting the mouse on a name while the program is suspended runs function calls in the program. Causes: crates/rustpy-ui/src/debug_editor.rs:279-300 (hover_expression also walks back over `(...)`, per its comment 'f(x).b'); crates/rustpy-ui/src/debug_panel.rs:911-919 (editor_hover sends that expression to evaluate_hover after 0.4 s); crates/rustpy-debug/src/session.rs:1000 (evaluate with context 'hover', which pydevd runs with no side-effect guard). Repro, both as an integration test and in a headless smoke run (scripts/smoke.sh, Xvfb): data.txt contains first/…
- FIXED (edited files veto debugger breakpoint moves for the session): original finding: [HIGH, regression, confirmed in the real app] Editing a file while a debug session is active moves its breakpoints to wrong lines and saves them. The edit (crates/rustpy-ui/src/app.rs:8543-8546) shifts the breakpoints and re-sends them at once. pydevd checks the lines against the file ON DISK (pydevd_api._get_code_lines compiles the file) and snaps each to the PRECEDING line with code. crates/rustpy-debug/src/session.rs:555-571 (setBreakpoints response) and :521-534 (breakpoint event) record that as a move. crates/rustpy-ui/src/app/debugger_ui.rs:31-43 (debug_tick) applies it with BreakpointSt…
- RESOLVED (historical merge already integrated): original finding: [MERGE] The branch no longer merges cleanly into current main (06c9929, one commit after merge-base 9b0c736). `git merge-tree --write-tree main worktree-wf_9e765b85-5d3-1` reports CONFLICT (content) in crates/rustpy-ui/src/app.rs on the IdeApp struct literal (branch line 512): main replaced `param_info_auto: false` with `param_info_at: None, quick_doc_at: None`, and the branch replaced `breakpoints: std::collections::HashMap::new()` with `Default::default()`. The fix is trivial, but the branch needs another main merge and a re-test before it can land.
- FIXED (text drafts commit on focus loss or close): original finding: [LOW] The breakpoint popup applies every keystroke immediately: crates/rustpy-ui/src/app/debugger_ui.rs:190 and 214-217 send the breakpoint to the running session and rewrite workspace.json per character. The Breakpoints dialog does the same for exception class names (debugger_ui.rs:339 and 351-361). While the program runs, half-typed conditions reach debugpy: typing `i > 30` first sends `i`, which is true and suspends the program early. Measured: the condition `i >` on a busy loop produced about 120 'Error while evaluating expression in conditional breakpoint' messages (615 lines) per second …
- FIXED (logical multiline headers keep nested scope bodies excluded): original finding: [LOW, display only] At a module-level stop, inline values also annotate function bodies higher in the file with module values. crates/rustpy-ui/src/debug_editor.rs:103-105: for `<module>`, function_start goes back up to 400 lines, so function bodies above are scanned too. With `def scale(v): return v * 2 ... v = 10`, both the def line and the return line show `v: 10`, although that `v` is the function's parameter (verified through inline_values).


## Code insight 2: flow-sensitive inference, deprecation, suppression, keyword completion

State: independently re-audited on 2026-10-11; all original findings resolved.
Semantic (348), text (20), packages (35), and relevant UI regressions passed. An
independent interpreter-configured narrowing probe produced no reported false
positive. A warmed 4,353-file / approximately 54 MB deprecation probe took 281 us
per inspection; names are cached per file version, with cheap file enumeration
remaining. No GUI checks were claimed for this source/probe audit.

- FIXED (provisional cycle cache bounds loop inference): original finding: BLOCKER: flow-sensitive inference blows up exponentially and freezes the UI. Line numbers are at f9dcd5b. In crates/rustpy-semantic/src/infer.rs:191-209, type_of_binding never caches a result computed while a cycle was cut (`if self.cycles.get() == before`). narrow.rs:61-95 (reach_type) and narrow.rs:48 (aug_assign_read_type) evaluate every loop-carried binding. Inside a loop, every rebinding depends on all the others, so nothing gets cached and every ordering is explored. Repro, 15 lines (/tmp/claude-0/-root-rustpy/a6a1b3b4-bebe-40f1-99c4-7574c334265a/scratchpad/verifyB-probe/snip/plain_0_6.p…
- NOT REPRODUCIBLE (interpreter-configured narrowed len probe passes): original finding: New PyTypeChecker false positives when an interpreter is configured (the normal setup). inspections/type_check.rs:127-131 now type-checks any name with exactly one reaching binding, and that name's type is narrowed. Example: `def h(s):` / `if not isinstance(s, str): raise TypeError('x')` / `return len(s)` reports "Expected type 'Sized', got 'str' instead"; base reports nothing. Corpus diff with /usr/lib/python3.12 and dist-packages on the search path: +222 PyTypeChecker on stdlib (e.g. _collections_abc.py:470, _pydatetime.py:998, argparse.py:342) and +194 on site-packages (attr/_make.py:973 "E…
- FIXED (all overload declarations checked): original finding: PyDeprecation false positive on imports of overloaded functions. In inspections/deprecation.rs:41-53, the IMPORT_FROM_STMT branch checks the single def that resolve_in_module returns, which is the last overload. With no interpreter configured (bundled typeshed), these imports are reported and struck through even when used correctly: `from contextlib import contextmanager` (also with `@contextmanager def cm() -> Generator[int, None, None]`), `from contextlib import asynccontextmanager`, `from logging import getLevelName`, `from urllib.request import urlopen`, `from shlex import split`, `from xm…
- FIXED (deprecated names cached per file version): original finding: PyDeprecation scans every loaded file on every inspection, on the UI thread. inspections/deprecation.rs:119-160 (Candidates::new) runs per inspect() call: it iterates db.all_files(), checks text.contains("deprecated") on each file and walks the defs of each match. Measured with 4,353 files (54 MB) loaded: inspecting an 8-line file goes from 0.5 ms to 99.5 ms per call. Find Usages and Rename load every project .py into the database (usages.rs:280), so large projects pay this on every edit pause.
- FIXED (token-aware logical-line suppression placement): original finding: The 'Suppress with # noqa: CODE' fix makes wrong edits. inspections/suppress.rs:265-275 appends ` # noqa: CODE` to the physical line without looking at tokens. (a) E501 on a line inside a triple-quoted string or docstring: the text is inserted into the string literal, changing its runtime value, and E501 is still reported afterwards (`def f():` / `s = """` / `<130 chars>` / `"""`). (b) A long line ending in a backslash continuation: `x = <long> + \` becomes `x = <long> + \ # noqa: E501`, a syntax error ('unexpected character after line continuation character').
- FIXED (nested bracket and lambda completion guards): original finding: Keyword-argument completion appears where keywords are invalid. calls.rs:352-363 only checks that the text before the prefix ends with '(' or ','. call_context then takes the enclosing call's ARG_LIST, so `name=` items (priority 0, ranked first) appear inside nested brackets and lambda parameters. Examples: `sorted([a, k` puts key= first; `print(1, (2, s` and `print(x[1, s` put sep= and flush= first; `max({1: 2, k` offers key=; `sorted(xs, key=lambda a, r` offers reverse=. Accepting the top item produces invalid code.
- FIXED (namespace mapping and both suppression boundaries have regressions): original finding: Minor: (a) rustpy-packages/src/distributions.rs:93-106 falls back to the top-level name for namespace packages, so `import google.cloud.firestore` offers "Install package 'google'", an unrelated PyPI project. The test even asserts google.colab maps to 'google'. (b) suppress.rs:250: 'Suppress ... for statement' on a ';'-joined statement inside a def (`x = 1; y = undefined_q`) inserts the comment above the `def`, which silences the whole function under a 'statement' label. (c) suppress.rs:153-170 (covered_statement): a `# noinspection X` left as the last line of a function body covers the next t…


## Run/test configurations

State: follow-up finished (`e9903f1`), completion independently reviewed on 2026-10-11.
None of the seven findings reproduces any more. Validation: rustpy-run 60 tests,
rustpy-test 65 tests, rustpy-ui 534 tests (one ignored); touched-crate all-target clippy
with warnings denied; binary build; Python 3.12 / pytest 8.3.3 reporter probes;
headless smoke proving Ctrl+F5 after five context launches evict the server configuration,
plus running-session toolbar Rerun. The re-check found and fixed gaps noted under
findings 1, 3 and 5.

- NOT REPRODUCIBLE (fixed by `e9903f1`: the rerun is planned before anything stops). Smoke run: server.py running, five context runs evict its configuration, Ctrl+F5 on its tab starts a fresh `server` session. Gaps fixed now: the plan matched the stored configuration by name only, so a newer context configuration that took the evicted name (b/main.py for a/main.py) ran instead; a deleted permanent configuration was stored and saved again; a `$Prompt$` rerun stopped the session and closed its tab before the prompt, so Cancel lost it (`RunConfigStore::config_for_rerun`, `launch_now(…, replaces)`; tests `rerun_runs_the_sessions_own_configuration`, `rerun_replaces_a_session_only_when_the_new_run_starts`, `rerun_of_a_deleted_configuration_does_not_store_it_again`). Further completion: rerun stops and reaps the old process before executing its replacement (including test/console/terminal transitions), preserving its tab and output if process spawn fails; regression tests cover a server binding the same port with a slow SIGTERM handler and failed configuration/Run Anything spawns. Original finding: [Medium, destructive regression in the Rerun/Ctrl+F5 fix] crates/rustpy-ui/src/app/run_launch.rs:454-466 rerun_session() stops a running Run session and removes its tab and output (lines 458-459) before checking that its configuration or Run Anything command still exists. Temporary configurations are evicted after 5 newer temporary launches (RunConfigStore::upsert, crates/rustpy-run/src/config.rs:412), and every gutter ▶ or context launch creates one, so this is easy to reach. Reproduced headlessly with scripts/smoke.sh: open server.py (an infinite heartbeat loop), Ctrl+Shift+F10, then 5× Run …
- NOT REPRODUCIBLE (fixed by `e9903f1`): the keyword calls of assertDictEqual/ListEqual/TupleEqual/SetEqual/SequenceEqual/CountEqual/MultiLineEqual pass under unittest and pytest, and a failing keyword call gets its diff by parameter (the pre-fix reporter gives 6 TypeErrors on the same file). Original finding: [Medium, wrong test outcomes caused by the 'Click to see difference' fix] crates/rustpy-test/src/reporter.py:79: the equality-capture wrapper has the signature wrapper(self, first, second, *args, **kwargs), but it replaces assertDictEqual(d1,d2), assertListEqual(list1,list2), assertTupleEqual(tuple1,tuple2), assertSetEqual(set1,set2) and assertSequenceEqual(seq1,seq2). Valid keyword calls now raise TypeError in every IDE test run, for both the pytest and unittest frameworks. Repro (python 3.12, pytest 8.3.3): self.assertDictEqual(d1={'a':1}, d2={'a':1}) and the list/set/sequence equivalents pa…
- NOT REPRODUCIBLE (fixed by `e9903f1`: matched by the frame and line of the failing assert); both repros give no diff now. Gap fixed now: the same assert failing again in a loop without reaching its `==` (first failure caught) still showed the earlier diff; failures are now counted per assert through pytest's `_format_explanation` (test case `test_loop_fails_again_before_the_compare`). Original finding: [Low, misleading diff] reporter.py:162-168 PytestReporter._comparison() falls back to self.comparisons[-1] for any AssertionError, including when that comparison failed earlier in the test and was caught. Repro: `with pytest.raises(AssertionError): assert {'a': 1} == {'a': 2}`, then `assert x, 'x must be truthy'` with x=0. The result for the second failure carries expected "{'a': 2}" and actual "{'a': 1}", so '<Click to see difference>' shows an unrelated diff. The same happens for `try: assert [1] == [2]` / `except AssertionError: pass` / `assert 3 < 2` (verified).
- NOT REPRODUCIBLE (fixed by `e9903f1`): with `-s tests -p "*_test.py"` and no target the reporter runs only tests/thing_test.py (pre-fix: "cannot import *_test.py"). Original finding: [Low-medium regression from sending Unittests configurations to the Test Runner] run_launch.rs:175 together with reporter.py:530-533: run_unittest() makes every non-dash token a target, so unittest discovery options in Parameters no longer work. These options worked while the configuration ran as `python -m unittest discover …`. Repro: a Unittests configuration with an empty target, Parameters `-s tests -p "*_test.py"`, and a test in tests/thing_test.py. The run reports an error node "cannot import *_test.py: ModuleNotFoundError: No module named '*_test'" and exits 1, and the pattern is ignore…
- NOT REPRODUCIBLE (fixed by `e9903f1`: `same_target` compares `-k`/`-m`). Smoke run: with 'slow only' stored, Ctrl+Shift+F10 on test_x runs "pytest for test_a.test_x", 1 passed. Gap fixed now: the Tests window's Run on a node kept pytest's `-m` ("1 deselected", nothing ran); it drops `-m` like `-k` (`node_runs_drop_the_marker_filter`). Original finding: [Low] crates/rustpy-run/src/config.rs:148 (the same_target Pytest arm ignores keywords) together with resolve_temporary (config.rs:436): context launches reuse a stored pytest configuration whatever its -k. TestPanel::run_nodes, by contrast, deliberately drops -k because it 'could deselect explicitly chosen tests'. Repro: stored configuration 'slow only' {target tests/test_a.py::test_x, keywords 'slow'}; the ▶ on test_x launches 'slow only' (probe-confirmed), and pytest then reports '1 deselected' and runs nothing. Similarly, Project view "Run 'pytest in tests'" runs a stored `-k` configuratio…
- NOT REPRODUCIBLE (fixed by `e9903f1`): the unclosed line is skipped and reported, B and C are kept (`env_file_unterminated_quotes_skip_only_their_line`). Original finding: [Low] config.rs:270 and :279 parse_env_file: an unterminated quote silently consumes the rest of the .env file. `A='oops\nB=2\nC=3` yields only A = "oops\nB=2\nC=3\n"; B and C are lost and no error is reported (python-dotenv skips only the bad line). Same for an unterminated double quote.
- NOT REPRODUCIBLE (fixed by `e9903f1`: `unittest discover -s DIR [-t TOP]`). Smoke run with a venv whose pytest import fails: Project view › Debug on tests/ prints "Ran 2 tests … OK"; the same command under coverage and the profiler runner also runs 2 tests. Original finding: [Low, new feature incomplete] run_launch.rs:198-210 together with config.rs:354 unittest_cli_target: with an interpreter that has no pytest, Debug, Run with Coverage or Profile of a test directory from the Project view becomes `python -m unittest tests` ('tests' is passed through as a module name). Python 3.12 then prints 'Ran 0 tests … NO TESTS RAN', with or without __init__.py. Run on the same directory works through the reporter.

## Proxy, certificates, passwords

State: all listed findings independently reviewed and resolved on 2026-10-11.
Author `7ae066f` merged as `c9595a1`; integrated workspace Clippy and touched-crate
checks passed (`/tmp/rustpy-netsec-integrated-{clippy,tests}.log`). The four-branch
combined full suite also passed (2,348 tests, zero failures, 17 ignored). Native
Windows/macOS trust-store verification remains outside these Linux-host checks.

Resolution record (the original reports below are retained as reproduction notes):

- Unknown/locked proxy passwords send no login credentials to HTTP/SOCKS proxies
  or pip/uv; the proxy page explains the missing password. Loopback proxy regressions
  verify both HTTP and CONNECT requests before and after loading a password.
- Plain-HTTP bridge responses force `Connection: close`, including after interim
  responses, so pooled clients open a newly rewritten/authenticated connection for
  each request. Regressions cover keep-alive proxies and repeated GET/POST requests.
- Encrypted-file mutations take an OS file lock across threads, instances and
  processes; key creation is also serialized across databases sharing a key file.
  Temporary names have a process ID and monotonic counter. Unsupported locking
  refuses writes. Concurrent-process and partially written shared-key regressions pass.
- HTTP and SOCKS bridges verify client socket ownership and refuse unverifiable
  peers. HTTP rewriting also refuses absolute-form attacker targets. A separate-process
  regression verifies that a refused connection leaves the listener for its IDE client.
- Proxy host validation refuses hostname/port combinations while accepting genuine
  IPv6 literals, with a message identifying the separate Port number field.
- Deployment Save never writes a newly typed FTP password into deployment.json.
  Locked reads/writes ask to unlock; dismissal keeps newly typed passwords for the
  session and queues their eventual storage, with explicit status. Locked deployment
  Save/transfer and unlock/dismissal regressions pass.
- Reload/import requests the same background storage migration as Apply; failed
  migrations restore the previous storage setting. Migration regressions retain the
  proxy, AI and deployment secrets.
- Windows loads eligible native ROOT certificates, preserving effective TLS EKUs
  and excluding Disallowed entries; unverifiable store reads add no roots. macOS
  imports unrestricted trusted keychain roots, preserving user-domain overrides.
  Scoped trust is excluded rather than widened. Trust export files use private
  temporary directories. Host-run native-store fixtures and Windows cross-target
  clippy pass; Windows/macOS live stores were not exercised on this Linux host.
- README/configuration documentation correctly scopes manual proxies and describes
  worker-thread keyring access. The merge with current main was clean and kept
  `netsec_tick` before `global_shortcuts`.

Validation: workspace clippy (`--all-targets -D warnings`), tests for rustpy-net
(59), rustpy-secrets (25), rustpy-ui (523 passed, 1 ignored), 2 net doc tests,
Windows-gnu net/secrets clippy and the rebuilt IDE's Xvfb proxy/master-password
smoke checks pass. A full macOS cargo check stops in ring's C build because this
host lacks an Apple-capable C compiler; the actual macOS socket-ownership module
separately passes rustc metadata checking against the installed macOS target.
The CA stores add trust to the independent Mozilla roots, rather than replace the
OS's complete verifier. Bridges require Linux/macOS/Windows ownership checks;
password-file writes require a filesystem supporting advisory locks.


- [MEDIUM, credentials] Proxy credentials with an EMPTY password are sent while the remembered password has not been loaded. crates/rustpy-net/src/proxy.rs:144 always builds user=login, password=settings.password ("" until loaded), and proxy.rs:381 gives pip/uv `https_proxy=http://login:@host:port`. Networking is configured before the safe is read (crates/rustpy-ui/src/netsec.rs:37-44). The password only arrives later from the async Load (crates/rustpy-ui/src/app/netsec_ui.rs:168-173, 289-293). With a master-password database it arrives only after unlock, never after 'Not now', and never in a se…
- [LOW-MEDIUM, correctness] The plain-HTTP proxy bridge rewrites only the FIRST request on a connection, but ureq keeps the bridged connection in its pool. See crates/rustpy-net/src/http_bridge.rs:121-143 (forward rewrites one head, then relays raw bytes) and crates/rustpy-net/src/lib.rs:160-162. Repro: manual HTTP proxy with login, two calls to http://far.test/a and http://far.test/b on one agent (also happens on a same-host redirect in the HTTP Client). (a) A keep-alive proxy that ignores the bridge's `Connection: close` received the 2nd request as `GET /b HTTP/1.1` in origin form with no Prox…
- [LOW-MEDIUM, data loss] passwords.db has no lock across processes, and creating the key file is uncoordinated. Every IDE window is a separate process (crates/rustpy-ui/src/app/project_open.rs:44 spawns current_exe). The read-modify-write in crates/rustpy-secrets/src/file.rs:330-338 is only guarded by an in-process mutex per EncryptedFile. Key creation in file.rs:192-208 is first-writer-unsafe. Temp names `.{name}.{pid}.tmp` (file.rs:119-141) collide between two instances in one process. Repro: two processes each call EncryptedFile::set on a fresh config dir at the same instant, 60 trials. 6/60…
- [LOW, security, acknowledged by the author but confirmed exploitable] Bridge listeners on 127.0.0.1 accept the first loopback peer, and absolute-form targets are forwarded unchanged. See crates/rustpy-net/src/http_bridge.rs:158-173 with rewrite at :81, and crates/rustpy-net/src/socks.rs:210-231. Repro: call HttpProxyResolver::resolve("far.test:80"), then connect to the returned address from another client and send `GET http://attacker.example/steal`. The proxy logged that request with the victim's valid Proxy-Authorization. On a multi-user host another local user who wins the race (new LISTEN …
- [LOW, validation] A 'host:port' typed into the Host name field passes validation and is treated as an IPv6 literal. In crates/rustpy-net/src/proxy.rs:339-346 validate() has no check for a port. choose() then produces ProxyServer{host:"proxy.corp:3128", port:8080}. Repro: Manual proxy, host "proxy.corp:3128": validate() returns [] and the route shows 'HTTP proxy [proxy.corp:3128]:8080'. Requests fail with 'cannot resolve the proxy'.
- [LOW, secrets UX] With a locked master-password database, saving an FTP password in Deployment silently writes it back into .rustpy/deployment.json in plain text, without offering to unlock. crates/rustpy-ui/src/deploy_ui.rs:134-171: store_passwords gets Err(Locked), the password is put back into the file, and the status says 'kept in plain text'. This contradicts the UI texts at deploy_ui.rs:535 ('Passwords are never written to .rustpy/deployment.json') and crates/rustpy-ui/src/app/netsec_ui.rs:790. Transfers with a locked database also fall back to no password with only a log line (deploy_ui…
- [LOW, secrets] Reloading or importing settings that change `passwords` installs a new safe WITHOUT moving the secrets. Path: crates/rustpy-ui/src/app/netsec_ui.rs:230-242, then netsec::configure, then rustpy-secrets/src/lib.rs:427-443 (install only swaps the safe and clears the cache). Repro: secrets are in the keyring (Native); File › Manage IDE Settings › Import a bundle with "passwords": {"storage": "encrypted_file"}; restart. The AI key, proxy password and FTP passwords are no longer found; they stay orphaned in the keyring. Apply goes through SafeJob::Switch; reload should too.
- [LOW, platform gap] 'Trust the operating system's certificate authorities' has no effect on Windows. crates/rustpy-net/src/certs.rs:300-341 reads only Unix PEM bundles or SSL_CERT_FILE, and on macOS it ignores Keychain-installed CAs. The checkbox (netsec_ui.rs:615) does not say so. On a Windows machine behind a corporate TLS-inspecting proxy, its CA, installed in the Windows store, is not trusted. Prompt-accepted certificates are pinned per host, so the user gets one 'Untrusted Server's Certificate' prompt per host (pypi.org, api.osv.dev, api.anthropic.com, api.github.com, ...) unless they fin…
- [NIT, docs] README.md:39 says the proxy settings are 'used by every network feature'. Git (push/pull/clone) and FTP deployment through curl do not use a manual proxy, as the author's own risk notes say. Also, 'All keyring calls run on one background thread' is not accurate: deployment password reads and writes run on DeployUi worker threads (deploy_ui.rs:73, :134 and the read in open_config). None run on the UI thread.
- [INFO, merge] The branch no longer merges cleanly into current main (9b0c736). Conflicts are in crates/rustpy-settings/src/lib.rs (tests), crates/rustpy-ui/Cargo.toml (deps), crates/rustpy-ui/src/app.rs (mod list) and crates/rustpy-ui/src/app/settings_ui.rs (page_modified arms). All are trivial adjacent additions; keep both sides. In the merged ui(), netsec_tick still runs right before global_shortcuts.
- [INFO, no action needed: what was verified] Workspace clippy with --all-targets -D warnings: clean. Windows-gnu clippy of rustpy-net and rustpy-secrets: clean. cargo test for rustpy-core, settings, packages, ai, http, ui, net, secrets and deploy: 375 passed, 0 failed. A 300k-mutation fuzz of the X.509 parser found no panics. 8 parallel connections to an untrusted host raised one prompt, and all 8 continued after Accept. The IPv6 HTTP proxy works end to end. The real Secret Service path (set, get, overwrite, keys, delete, file-to-keyring move) passes against gnome-keyring in an isolated dbus-ru…

## Persistent symbol index

State: independently reviewed and completed on 2026-10-11; author `ef469b2`,
merged as `a3873f9`. All original findings are resolved. Index tests (41 plus the
hostile-memory integration), UI tests (527 plus two integration tests), targeted
all-target clippy and binary build passed. Xvfb verified a valid 11,000-term
`__all__`, a visible asynchronous import popup, Enter inserting the import and
identifier, and indexing progress separated from the project path. The combined
main workspace gate is running; platform GUI coverage is Linux/Xvfb.

Further review preserved semantic unsaved-buffer reexports and defining-package
public reexport ranking under the eight-external-package offer cap. Explicit
completion now scans on a separate worker using isolated analysis state, with
editor-version/path/caret validation before installation. Cancelled results and
old bundle/index allocations are dropped on background workers.

Original findings retained below, each marked with its verified resolution.

- FIXED (iterative extraction and larger parser stacks): original finding: BLOCKER, process crash: crates/rustpy-index/src/extract.rs:403-417. `collect_strings` recurses once per `+` term, and extraction runs on default 2 MiB stacks: the scoped workers at crates/rustpy-index/src/build.rs:313-316, spawned from the job thread at crates/rustpy-ui/src/symbol_index.rs:725. A valid file (CPython 3.12 compiles and runs it) of `__all__ = ['a'] + ['b'] + ...` with 9,500 terms (76 KB) prints "thread '<unknown>' has overflowed its stack / fatal runtime error: stack overflow, aborting"; 8,000 terms is fine. End to end: scripts/smoke.sh on a project with main.py plus that gen.py …
- FIXED (worker-derived shared snapshots and background destruction): original finding: UI freeze on every project-index change: crates/rustpy-ui/src/app/index_ui.rs:36-39 calls project_symbol_list (crates/rustpy-ui/src/symbol_index.rs:780-782). That uses SymbolIndex::declarations (crates/rustpy-index/src/index.rs:720-722), which builds a full SymbolHit (several Strings, a PathBuf and the container join) for every project symbol before filtering to module-level ones. snapshot() also builds file_paths() at crates/rustpy-ui/src/symbol_index.rs:361. Both run on the UI thread after each debounced .py save, git checkout and the initial load. Measured: 17.7k files / 766k symbols took 0…
- FIXED (consumed-stream ratio, padding rejection, bounded decoding): original finding: Hostile-bundle memory blow-up, so the 'can't exhaust memory' claim is false: crates/rustpy-index/src/format.rs:116-125 takes the ratio limit from the whole rest of the file, so padding after the zlib stream raises it. decode_body and derive then allocate about 24 bytes per 1-byte string (format.rs:183-189; index.rs:480-498: counts, starts, fill, row_of, spans). A crafted 1.0 MB .rpidx (64 MB body of empty strings plus padding) made IndexStore::import_bundle peak at 1.19 GB RSS and run 23 s before refusing it. IndexStore::load, which load_bundles (store.rs:206-221) runs for shared/ and shared-i…
- FIXED (Other/editable roots excluded from export): original finding: Privacy: crates/rustpy-ui/src/symbol_index.rs:669 also exports RootKind::Other roots when 'Include site-packages' is checked. Those include editable-install source directories from .pth files, i.e. the user's own project. Test: sys.path [site-packages, secretproj/src]; the exported bundle contains acme_billing.connect with detail "(host='db.internal.acme.example', password='hunter2')". The checkbox says 'Also export installed packages' (index_ui.rs:91), and docs/configuration-directories.md presents bundles as stdlib/site-packages 'without local paths'. Repro: v_bundle_with_packages_carries_ed…
- FIXED (visited traversal, query budgets, bounded external offers): original finding: Cubic star-import fan-out: crates/rustpy-index/src/index.rs:934-956. offer() follows star_importers three levels deep with no visited set, so the cost is O(fan-out^3) per offered symbol. It runs on the UI thread for second-press completion (crates/rustpy-ui/src/app.rs:1848) and the Alt+Enter import fixes (index_ui.rs:267). With 40 modules that star-import each other (25 defs each), import_candidates('alpha') took 14 s. The real local environment is fine (worst single-letter lookup 51 ms, not the claimed 1-16 ms), but a hostile bundle (its symbols are trusted for stdlib file hashes) or an unusu…
- FIXED (public test packages retained): original finding: Public packages named test are dropped: crates/rustpy-index/src/build.rs:139 and 186 skip every directory named test/tests at any depth. django/test (TestCase, Client, RequestFactory, override_settings) and twisted/test/proto_helpers are never indexed: no Go to Class with non-project items, no completion, no 'Import from django.test import TestCase' fix. Test: only `django` is indexed and exact_import_candidates('TestCase') is empty (v_django_test_package_is_not_indexed).
- RESOLVED (reviewed branch merged into current main): original finding: Merge with current main (ddff8ab): `git merge-tree --write-tree main worktree-wf_1af71fd6-bc5-4` reports content conflicts in 6 files: crates/rustpy-search/src/lib.rs, crates/rustpy-ui/Cargo.toml, crates/rustpy-ui/src/app.rs, crates/rustpy-ui/src/app/settings_ui.rs, crates/rustpy-ui/src/lib.rs and crates/rustpy-ui/src/search_ui.rs. Only app.rs and settings_ui.rs were flagged. main's 258b191 fixed the same Search Everywhere height bug differently on the same line (min_scrolled_height(rows_h) vs 420.0). main also added project_files_excluding for Excluded folders, so project_sources (crates/rust…
- FIXED (bundle decoding outside the cache lock): original finding: Lock held during slow I/O: crates/rustpy-ui/src/symbol_index.rs:538 holds the `bundles` parking_lot mutex on the job thread while load_bundles decodes every bundle. The UI thread takes the same lock in poll() when an import or export finishes (line 597) and in delete() (line 520). Clicking Import, Export or Delete while a library rebuild is loading bundles blocks the UI for the whole load (seconds for large bundles, about 12 s for the crafted one above).
- FIXED (explicit import search runs on a separate worker): original finding: Explicit Ctrl+Space that finds nothing: crates/rustpy-ui/src/app.rs:1845 now runs second_press_complete_with on the first press. That existing code walks the whole project (rustpy_search::project_files) and parses every unloaded project .py file via ensure_loaded on the UI thread. Before, this needed a deliberate second press; now a common keystroke can stall large projects for seconds the first time.
- FIXED (cancellation rechecked under publication lock): original finding: Cancellation race: crates/rustpy-ui/src/symbol_index.rs:748-753 saves the refreshed index without re-checking progress.is_cancelled(). A Delete in Settings (lines 505-524) that lands while a refresh is finishing is undone when the job re-creates the file, even though the slot is marked 'not rebuilt until asked'.
- FIXED (fallback classes with bases remain visible): original finding: Minor: crates/rustpy-ui/src/search_ui.rs:449-452. After the project index is deleted, the fallback search uses the index-derived everywhere.symbols with the line-scan heuristic `classes_only && !detail.is_empty()`, so Go to Class hides every class that has base classes.
- FIXED (progress separated from status text): original finding: Minor: in the smoke screenshot (scratchpad/verifyD-smoke/ok.png) the status-bar indexing progress bar (crates/rustpy-ui/src/app/index_ui.rs:52-56) is drawn over the left-hand status text (the project path).


## Plugins UI

State: follow-up completed and independently reviewed on 2026-10-11. All original
findings have regressions and pass: plugins (84), settings (47), UI (525; one existing
ignored test), and three doc tests; all-target clippy for those crates is clean. The
rebuilt IDE's Xvfb smoke shows the hostile-file watcher printing shell syntax literally
(exit 0, no PWNED file) and the plugin's current grammar highlighting `x` in `.toy`.
Windows-specific path rejection is covered by platform-neutral tests; no Windows GUI
was run.
Re-checked on 2026-10-10 against main, where the External Tools merge had replaced the `sh` script runner with direct
execution for every tool (the user's, File Watchers and plugin tools): five findings no
longer reproduce; the `$PluginDir$` path check reproduced in a new form and is fixed. The
unused `sh` script machinery (`rustpy_plugins::tool_script`, `shell.rs`) was removed;
plugin tools are now checked and quoted in the IDE's External Tools syntax
(`rustpy-plugins/src/command.rs`). Further audit found that literal runtime macro names
inside the configuration directory (for example `$FilePath$` and `$Prompt$`) were expanded
again when running a plugin tool. Installation now escapes literal dollars, the runtime
reads `$$` as one literal dollar, and prompt detection respects that escape. The real-runner
`plugin_tools_get_their_exact_paths` regression also covers literal macro names and newline
characters in the configuration directory.

- NOT REPRODUCIBLE: tools run their program directly, so a file name is an argument and the
  IDE never reads it as shell syntax. Smoke (Xvfb) with this exact watcher on
  `x;touch PWNED;.py`: printf prints `[$(basename …/x;touch PWNED;.py)]` literally, no PWNED.
  Regression test `plugin_host::tests::file_names_never_run_as_commands` (real runner).
  Original finding: SECURITY CLAIM NOT TRUE for user External Tools and File Watchers. crates/rustpy-plugins/src/shell.rs:108-118 (substitute_all) only tracks ', " and \. It does not track `$(…)` or backquote nesting. Yet docs/configuration-directories.md:166-168, crates/rustpy-ui/src/plugin_host.rs:278-281 and shell.rs:131-133 promise that a file name 'never runs as a command'. Verified in the real IDE (scripts/smoke.sh, Xvfb): settings.json has a file watcher {pattern "*.py", program "printf", arguments `'[%s]\n' "$(basename $FilePath$)"`}. Open proj/`x;touch PWNED;.py`, type a character, press Ctrl+S, and proj…
- NOT REPRODUCIBLE (fixed by 6cdbae0): `SKIP_DIRS` holds `plugins` (any case) for export
  and import; `settings_bundles_leave_plugins_out` replays this repro (the plugin stays out of
  B). Original finding: Settings export/import (File › Manage IDE Settings) now carries <config>/plugins/ without any install handling. crates/rustpy-settings/src/bundle.rs:11 SKIP_DIRS does not list 'plugins', import uses plain fs::write, and the branch reloads plugins after an import (crates/rustpy-ui/src/app.rs:4860; the plugin_host::reload doc names this case). Verified: install a plugin whose tool is `$PluginDir$/bin/run.sh` (0755) into config A, then export_bundle(A) and import_bundle(B). The plugin is active in B, but bin/run.sh is 0644, and running the tool the way the IDE does exits 126 'Permission denied'. …
- NOT REPRODUCIBLE (fixed by 6cdbae0, grammar contributions carry the file's SHA-256): smoke
  with Demo Kit 1.2.0 and sample.toy open, Settings › Plugins › Install Plugin from Disk…
  1.3.0: the editor at once highlights only `x`. Test `a_plugin_update_brings_its_new_grammar`.
  Original finding: A plugin update does not reload its TextMate grammar until restart, which contradicts 'changes apply without a restart'. crates/rustpy-ui/src/app/textmate_bundles.rs:361-372 (set_plugin_grammars) compares GrammarContribution values (plugin_id/path/language/extensions/scope_name). These are the same across versions because the path is <plugins>/<id>/…, so new grammar contents are never reloaded. Verified headless: Demo Kit 1.2.0 (highlights let/print and strings) with sample.toy open. Settings › Plugins › Install Plugin from Disk… version 1.3.0, whose grammar highlights only `x`, then OK. plugi…
- NOT REPRODUCIBLE (fixed by 6cdbae0): a backup is restored only next to the staging
  directory of the same upgrade; `an_uninstalled_plugin_does_not_come_back_from_a_stale_backup`
  replays this repro. Original finding: reload() restores backups of uninstalled plugins. crates/rustpy-plugins/src/registry.rs:480-526, restore_to at 509-513. A `.old-*` backup that replace_dir could not delete (the case the original review raised) is renamed back whenever <plugins>/<id> is missing, including after the user uninstalls or deletes the plugin. rename keeps the plugin folder's install-time mtime, so the 'older than an hour' guard is usually met at once. It is not a crash signal. Verified: install com.example.back, leave .old-1-2-3 holding its plugin.json (mtime 3 h ago), uninstall, then PluginRegistry::load. The plugin…
- FIXED (it reproduced again after the External Tools merge): 6cdbae0 checked commands as
  `sh` reads them, but the IDE now reads them without escapes. `$PluginDir$/x\..\..\esc.bat`
  passed as the file `x....esc.bat` while Windows runs `<plugins>/../esc.bat`;
  `$PluginDir$/bin/'run'.sh` installed but the IDE ran the literal `…/bin/'run'.sh`; and the
  `sh` quoting of `$PluginDir$` broke plugin tools whose configuration directory has a `'`
  (the program became `…/it\s`) and doubled backslashes inside `"…"`. Validation and
  `$PluginDir$` now use the IDE's syntax, and the program is written as the one word that was
  checked. Tests: `backslashes_in_plugin_paths_are_not_escapes`,
  `programs_are_checked_as_the_ide_reads_them`, `plugin_host::tests::plugin_tools_get_their_exact_paths`
  (real runner, a configuration directory named with `'`, `"`, `$`, `\` and a backquote);
  smoke: a plugin tool run from Tools › External Tools with the config dir `it's "cfg"`.
  Original finding: $PluginDir$ program paths are not checked after quote removal; only arguments are. crates/rustpy-plugins/src/manifest.rs:554-557 runs check_macro_path on the raw program, and paths.rs NOT_PORTABLE does not include `'`. contrib.rs:1025-1040 checks the literal file. Verified: program `$PluginDir$/'..'/'..'/esc.sh`, with a literal file `'..'/'..'/esc.sh` in the plugin, validates and installs (that literal file gets chmod +x). Run the way the IDE runs it, it executes <config>/esc.sh, which is outside the plugin. A tool can already run `sh -c`, so the plugin gains no new capability. But the claim t…
- NOT REPRODUCIBLE: the runner fills macros in after splitting, so a value is never
  re-read; a file named `line\nbreak.py` reaches the program exactly
  (`file_names_never_run_as_commands`), and `command.rs` tests cover line breaks in
  `$PluginDir$`. Original finding: Minor: inside "…" a newline in a macro value is written as backslash-newline (crates/rustpy-plugins/src/shell.rs:160-166), and sh removes that as a line continuation. With `"$FilePath$"` and the value `/p/a\nb.py`, the program gets `/p/ab.py` (verified with sh). This contradicts 'the shell reads exactly that text'. Fix: close and reopen the quote, for example `"'…'"`, for values that contain a newline.

## Git workflows

State: independently re-audited on 2026-10-11; all original Git-workflow findings
are fixed or historical. Real-repository workflow tests (eight) and relevant VCS/UI
regressions passed. The Core cross-owner job-overlap repair is now independently
reviewed and merged as `abd5975`, with integrated VCS/UI checks and native Xvfb evidence.

- FIXED (save-on-arbitrary-press removed; explicit save checks disk conflicts): original finding: HIGH, data loss: the new save-on-press in the Git tool window (crates/rustpy-ui/src/app/git_workflows.rs:65 pressed_in, :125 save_before_git_panel_input, called at crates/rustpy-ui/src/app.rs:6427) saves every modified editor on any press inside the panel's rectangle. It ignores floating dialogs and popups on top of the panel, and it ignores pending external-change conflicts. Reproduced headlessly with scripts/smoke.sh (Xvfb 1400x900). A control build with only that call commented out behaves correctly in each case. (a) Type 'xyz' into a.py, drag the Git panel's top edge from y=573 to y=230, p…
- FIXED (untracked blockers refused; tracked conflict stash retained): original finding: MEDIUM, silent corruption plus dropped safety net: smart_checkout stashes untracked files (crates/rustpy-vcs/src/workflow.rs:188, include_untracked=true) but detects re-apply conflicts only from index entries (:201-203). When an untracked file collides with a tracked file on the target branch, libgit2 writes conflict markers into it without index conflicts, so the stash is dropped and success is reported. Repro (rustpy-vcs integration test using the workflow tests' remote_setup): create_branch_from('feature','origin/feature',false); write an untracked f.py with 'my untracked f\n' (feature trac…
- FIXED (full branch refs defeat tag shadowing): original finding: MEDIUM-LOW, the remote-checkout fix can still detach HEAD (its doc says 'HEAD is never detached'). checkout_remote_branch calls checkout_branch(&short) at crates/rustpy-vcs/src/workflow.rs:131 and :144. checkout_branch (crates/rustpy-vcs/src/lib.rs:267-268) resolves the short name with revparse_ext, and git's lookup order puts refs/tags/<name> before refs/heads/<name>. Repro: in the work clone run `git tag feature` (at main), then checkout_remote_branch('origin/feature') returns Ok("Checked out new branch 'feature' tracking 'origin/feature'"). Yet current_branch() is 'HEAD detached at <main sh…
- RESOLVED (historical merge already integrated with protections retained): original finding: MERGE HAZARD: the branch (merge-base 97f4dac, 46 commits behind main) has content conflicts with main in 5 files (git merge-tree): crates/rustpy-settings/src/lib.rs, crates/rustpy-ui/src/app.rs, crates/rustpy-ui/src/editor/view.rs, crates/rustpy-ui/src/git_panel.rs, crates/rustpy-vcs/src/lib.rs. Since the branch point, main has added: Local History snapshots before checkout, merge, update and pull (snapshot_working_tree), confirmations for Abort, Rollback, Reset --hard and stash drop (Confirm), a bytes-exact rollback (head_bytes) and keymap.lookup_key with physical keys. The branch's replaceme…
- FIXED (only Git workflow completion selects the conflict panel): original finding: LOW: after_background_job (crates/rustpy-ui/src/app/git_workflows.rs:109-118, called at app.rs:8657 for every finished background job, including docker commands and push) switches the bottom tool window to Git › Local Changes whenever unresolved conflicts exist. Repro: leave a merge with conflicts in progress, run any docker command from Services: the Terminal or Services tool window is replaced by Git.
- FIXED (inferred unstaged renames remain unchecked): original finding: LOW, policy: a deleted tracked file plus a similar new untracked file is now one Renamed entry, which refresh() checks by default (only Untracked entries start unchecked), and commit() adds the new path. Repro: delete a.py and create secrets.py with mostly the same lines; status() returns a single Renamed entry 'secrets.py (renamed from a.py)', checked by default, so a plain Commit adds secrets.py although it was never added. PyCharm shows it as an unversioned, unchecked file.


## Reviews of previously unreviewed merges

- Command-line launcher: the two independently reproduced findings are FIXED
  by reviewed `f9b4ee5`, merged as `2709fb1` on 2026-10-11. Named inspection
  workers have a 16 MiB stack; a valid 9,500-term input no longer aborts. Parsed
  LSP dispatch honors global options before the subcommand. CLI help and shell
  completions include LSP. Independent actual-binary help/error/inspection and
  stdio checks passed.
- `rustpy lsp`: the two independently reproduced findings are FIXED by the same
  reviewed commit. Captured open buffers have private prepared analysis/index
  generations; changed epochs reject stale responses as `ContentModified` for
  both WorkspaceEdit formats. Unsaved declarations refresh completion/import
  fixes and closing a buffer restores disk symbols. Stale completion resolve
  data is rejected. Original repros and tracked real-stdio fixture passed
  independently. Integrated workspace clippy, CLI/LSP/main/UI tests passed;
  rebuilt main passed the tracked fixture. Logs are
  `/tmp/rustpy-cli-lsp-integrated-{clippy,tests,build,stdio}.log`. Closed files
  retain existing disk freshness semantics; watched changes invalidate epochs.
- Distribution: all five reproduced findings FIXED by independently reviewed
  `805fad3`, merged as `2767842`. Release pages and redirect hops use shared IDE
  network settings; bounded pagination finds later stable releases and rejects
  incomplete feeds. Results from a previous repository cannot publish or advance
  timestamps. Flatpak architecture is consistent across builder, bundle and
  filename; both macOS bundle version fields use numeric SemVer core. Independent
  updater/UI tests, copied packaging-script probes and Xvfb update-dialog checks
  passed. Native installation, cross-architecture execution, signing/notarization
  and live release-workflow execution remain unverified.
- QA-sweep: native Xvfb tabs/focus checks passed 29 bounded probes
  (`/tmp/rustpy-tabs-focus-qa/evidence.json`); run/rename checks covered 15 cases
  (`/tmp/rustpy-run-rename-artifacts/outcomes.md`). Find/replace checks covered
  sequential replacement, multiline selection, Enter/query focus and navigation
  focus. A reproduced zero-width Replace in Files defect is FIXED by reviewed
  `928bb33`, merged as `9bb6198`: anchors now insert into both open buffers and
  closed files. Native prefix/suffix checks, undo/dirty-state regression and 480
  independent source probes passed (`/tmp/rustpy-qa-find-recheck/`). Initial loaded
  Save pauses remain recorded; warm serial repeats had no freeze messages.
  All six original debugger/console cases passed on pinned `2709fb1`, including
  Run to Cursor cleanup, debug stdin/options, completion layout, long status and
  console Stop across hide/reopen (`/tmp/rustpy-debugconsole-qa/outcomes.json`).
  Refreshed combined-main Xvfb prefix replacement saved both files correctly
  (`/tmp/rustpy-reviewed-final-smoke/`). The refused-rename modified-badge
  follow-up is repaired by independently reviewed `7e4e5b7`, merged as `452e7b9`.
  Clean/dirty/cancel native probes and save/undo/history regressions passed;
  integrated workspace Clippy, text/UI tests (585 passed, zero failed, one
  ignored), rebuilt binary and tracked real-stdio checks passed. This follow-up
  is RESOLVED. Logs: `/tmp/rustpy-rename-restored-integrated-*.log`.
- Code insight 3: all three reproduced origin/abstract-enforcement defects FIXED
  by independently reviewed `acadf90`, merged as `e50e38f`. Deepest explicit
  project roots determine project ownership without unlocking nested virtualenv
  packages; project declarations no longer receive unrelated PyPI links.
  Abstract enforcement follows resolved ABC/ABCMeta/Protocol declarations rather
  than arbitrary user class names. Independent original source probes, semantic
  and UI regressions, CPython comparisons, and native editable-project/read-only
  library checks passed (`/tmp/rustpy-insight3-smoke/`). These repairs do not claim
  complete code-insight feature parity.
- Combined main verification through `e50e38f`: workspace all-target Clippy with
  warnings denied, full workspace tests (2,381 passed, zero failed, 17 ignored),
  desktop build and tracked real-stdio regression all passed. Logs:
  `/tmp/rustpy-reviewed-repairs-integrated-{clippy,tests,build,stdio}.log`.
- Black-compatible formatter: original data-corruption findings FIXED by
  independently reviewed `c3f380d`, merged as `099f241` on 2026-10-11. Range edits
  preserve complete statements and unselected text, including CRLF offsets;
  bytes Unicode-looking escapes preserve their runtime bytes. Full formatter
  tests (60) and independent CPython AST probes over 465 overlapping byte
  selections passed. Integrated workspace clippy and formatter/settings/UI
  tests passed (653 passed, one ignored). Repros remain under
  `/tmp/rustpy-formatter-audit/`.

## File and Code Templates, fonts, External Tools (merged 2026-10-10)

State: all six original findings independently re-audited on 2026-10-11 and
resolved. Six UI tests and 18 file-template tests passed. Independent 100k-nesting
and unclosed-opener probes were bounded; scan-heavy input hit the work budget.
Real `git check-ignore` verified personal settings excluded and shared templates
retained. This is source/process validation; no new native GUI check is claimed.
- a Project-scheme draft is dropped when the scheme or project changes, so it is never saved to another store;
- `#if` nesting is capped at 64 levels, so a project template can no longer overflow the stack;
- tokenizing charges the bytes it scans, and openers with no `)` ahead are not scanned at all, so templates full of unclosed `#if(` cannot freeze the UI;
- Save refuses a name that another template already has;
- the `.gitignore` template matches `.rustpy/` at any depth;
- YAML/HTML templates accept `.yml`/`.htm`.
