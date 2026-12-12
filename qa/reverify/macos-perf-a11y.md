# macOS: performance targets (row 815) and VoiceOver (row 828)

Measured 2026-12-12 on GitHub-hosted `macos-15` runners through
`.github/workflows/accept-macos-perf-a11y.yml` (manual dispatch, branch
`verify/accept-macos-perf-a11y`). Runner: macOS 15.8.3 (24H241), `VirtualMac2,1`, Apple M1 (Virtual),
3 vCPU, 7 GB, no GPU — the IDE's GL context reports **Apple Software Renderer**. A hosted VM is
**indicative, not real-hardware acceptance**; nothing here was run on a physical Mac.

Scripts: `scripts/qa/macos-perf-a11y/perf_macos.py` (macOS adapter around `qa/performance/driver.py`'s
workload, input script and `acceptance.evaluate`) and `voiceover_acceptance.py` (the macOS counterpart of
`qa/accessibility/orca_acceptance.py`). The release binary is built once per source tree and cached.

## Product bugs found and fixed

| Bug (macOS only) | Fix |
|---|---|
| A project window had an **empty accessibility tree**: macOS project windows are immediate viewports of a hidden root window and only the root window had an AccessKit adapter. VoiceOver could read the title bar and nothing else. | `vendor/eframe` `glow_integration.rs`: every non-root viewport window created hidden gets its own adapter (96581ccfc). |
| **No live-region announcement was ever spoken** (caret line/column, typing context, notifications, status): AccessKit's macOS adapter announces a live node's *value*; the IDE only set its name. | `a11y::set_live_text` sets both on macOS; used by the editor/status region and the notification region (0f081bc6a). |
| **⌥1 typed "¡"**: Option+key also arrives as text, so activating the Project view started a "¡" speed search. | A consumed Option shortcut drops its text (7657538b5). |
| **100k-file project peaked above 1 GB resident** (1,044–1,054 MB): freed index-build memory stayed resident; the housekeeping that trims it was glibc-only. | `rustphp_core::memory::release_free_memory` calls `malloc_zone_pressure_relief` on macOS (ece120531): 949–982 MB. |

Strict clippy for `aarch64-apple-darwin` (`rustphp-core`, `rustphp-ui` libs) passes locally; the unit
tests added with the fixes (`option_text_tests`, `live_text_carries_a_value_…`) have not been run
(verification stage).

## Performance (run 48986681688, commit d95baf58, release, 1 background worker)

Three standard runs per stage. macOS has no CPU affinity, so the 2-core cap is not applied (3 vCPU host).
The perf launch is the smoke route (`--screenshot`), which uses a single root window.

| Target | native10k (10k files) | memory100k (100k files) |
|---|---|---|
| Cold start < 2,000 ms | 316 / 355 / 1,232 ms ✔ | 793 / 947 / 1,072 ms ✔ |
| Typing p95 < 16 ms (57 samples) | 5.8 / 11.8 / 11.9 ms ✔ | 8.9 / 9.0 / 12.2 ms ✔ |
| Completion popup p95 < 100 ms (137 samples) | 73.3 / 80.4 ✔, 104.9 ms ✘ | 79.9 / 95.4 ✔, 102.9 ms ✘ |
| Peak resident memory < 1,000 MB | 334–379 MB ✔ | 949 / 955 / 982 MB ✔ |
| Physical footprint (informational) | 114–127 MB | 485–494 MB |
| Cancellation p95 < 100 ms | no sample | no sample |
| Watcher delivery < 2,000 ms | 31–96 ms ✔ | 15–48 ms ✔ |

Index completeness, background indexing, virtualization, Power Save, Invalidate Caches, watcher
coverage, normal exit and trace identity pass in all six runs.

- **Popup**: 2 of 6 runs miss by 3–5 ms. The slow samples are the explicit 2,000-item requests (80–118 ms
  each on this software-rendered VM; 36–58 ms on the Linux hardware GPU). Not a pass on this host.
- **Cancellation**: not exercised. A background analysis takes 21–35 ms here and always ends before the
  next request (300 ms after an edit), so no worker is ever superseded; a 300-edit run with a 4 ms
  interval sweep (run 48982235587) also produced none. There is no latency evidence either way.
- **Memory before the fix** (run 48977354688, commit 1db8e3a0): 1,044 / 1,054 MB ✘.
- Earlier runs: 48977354688 (first full run), 48982235587 (three runs lost to a driver error: Darwin
  returns EPERM when signalling an exited process group; fixed in the adapter).

## VoiceOver (run 48990341745, commit 5360bedc): 52/52 steps, 12/12 checks

VoiceOver was started on the runner with AppleScript control enabled; real key events were sent through
System Events; spoken output is VoiceOver's `content of last phrase`, read every 30 ms (70 phrases).
Focus and tree come from the AX API (AXUIElement).

- **Tree**: 103 application nodes (150 with AppKit's menu bar and title-bar buttons); outline with 5 rows,
  36 buttons, 32 toggles, main menu bar with named items, editor group with the document text.
  **0 unnamed interactive nodes.**
- **Editor caret**: "Line 2, column 1. Editable. 1 caret. Line context: function greet(string $name):
  string"; "Line 1, column 1 … <?php"; column 6 → 5; after typing, "Line 9, column 7 … Line context: echo 1".
- **Project view**: ⌥1 → "main.php outline row"; Down/Up → "util.php outline row" / "main.php outline row";
  Return → "Source editor: util.php group".
- **Tabs**: ⌥←/⌥→ → "Source editor: main.php group" / "… util.php group".
- **Settings** (⌘⌥S): "🔍 Search settings edit text"; Accessibility page → "selected Accessibility toggle
  button"; controls read with name, role and value ("Announce notifications checked checkbox", "Detect
  screen reader Screen reader support pop up button"); Test notification → "Information: Accessibility
  notification test"; Escape returns to the editor.
- **Go to Line** (⌘G): Tab stays inside the dialog; Escape returns to the editor.
- **Menus**: F10 → "New Project…"; Down → "New File…"; Right → first Edit entry; Escape, Escape → editor.

Runs before the fixes, for comparison: 48977354688 (empty tree: 0 application nodes, focus never left
the window), 48982235587 (tree exposed, no caret or notification speech).

## Open

- Real-hardware Mac: performance on a hardware GPU, and VoiceOver by ear. The popup target is not met
  in every run on the software-rendered VM.
- The Go to Line field has no accessible name of its own: VoiceOver says "edit text blank" (the dialog
  group is named "Go to Line:Column").
- VoiceOver said "rustphp is not responding" while Settings opened and during the first keystroke in its
  search field; the IDE logged a 2.4 s frame there in every run (release build, accessibility tree active).
- Viewport windows created visible (not hidden first) still get no adapter; the adapter must exist before
  a window is first shown. Project windows are created hidden and are covered.
- The wgpu backend and non-macOS child viewports are unchanged (root-window adapter only).
- NVDA (Windows) is a separate row item.

## Reproduce

    gh workflow run accept-macos-perf-a11y.yml --ref <branch> -R themuddfamily/rustphp \
        [-f suites=perf|voiceover] [-f perf_runs=3] [-f perf_extra=--extended-cancellation]
    gh run download <run> -R themuddfamily/rustphp   # macos-perf, macos-a11y artifacts

## 2026-12-12 — editor text control tried and not adopted on macOS

Branch fix/a11y-editor-edit-control makes the editor an editable text control on Linux and Windows (Orca and NVDA
then echo typed characters and read caret moves themselves). On macOS the same shape (AXTextArea, run 49005515044
at 20551a387, VoiceOver job rerun) did not work: VoiceOver read the text area's contents when it took the focus
("php", "function greet(string $name): string", "{", …, "You are currently on a text area") but spoke nothing for
Up, Left or the retyped line, and the per-move announcements were gone. macOS therefore keeps the group with
per-move announcements and the Document child (`native_text_control`). Run 49013891649 at 2c493940c: 51/52 steps,
every editor step passes as before ("Line 2, column 1 … Line context: function greet…", typing, line read).

The one failing step in both runs is "select Accessibility page (Space)" in Settings: the toggle becomes selected,
but the only phrase logged is VoiceOver's hint ("You are currently on a toggle button…"), not the page name. It
passed in run 48990341745; the editor is not involved. "rustphp is not responding" is still spoken when Settings opens.

Open: why VoiceOver does not follow the caret in the AXTextArea (selection-change notifications from the macOS
adapter, or VoiceOver needing to interact with the area) — needs a Mac to investigate.
