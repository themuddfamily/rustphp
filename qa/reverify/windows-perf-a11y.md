# Windows: performance targets (row 815) and NVDA acceptance (row 828)

Run on GitHub-hosted `windows-2025` runners (Windows Server 2025 10.0.26100, 4 logical CPUs = 2 cores, 16 GB, no GPU,
Defender real-time protection off) on 2026-12-12 through `.github/workflows/accept-windows-perf-a11y.yml` (manual
dispatch, branch `verify/accept-windows-perf-a11y`). Nothing was executed on the Windows host of the development PC.
Release build (`cargo build --locked --release -p rustphp --bin rustphp`, about 22 minutes on the runner); later runs
reuse the build artifact of an earlier run (`binary_run` input).

| Run | Commit (binary) | Runner CPU | What |
|---|---|---|---|
| 48974292182 | 64a5a47e | EPYC 9V45 | first run: harness works; workload inside the checkout (see finding 1); NVDA 40/54 |
| 48980416000 | 9a8df890 | — | adapter patch; UI-thread stack samples (cdb) of the slow frames; NVDA 65/66 |
| 48984344428 | 6c02c83f | EPYC (family 25) | changed-files fix; workload outside the checkout; IDE on CPUs 0,1 shared with the sampler |
| 48989054584 | 6c02c83f | EPYC 9V74 | IDE on CPUs 0,2, sampler on 1,3; full plan; NVDA 66/66 |
| 48992042106 | 6c02c83f | — | diagnostic: workload inside the checkout after the fix |
| 48992491973 | 64753bc7 | Xeon Platinum 8573C | final binary; full plan; NVDA 66/66 |

## Performance (row 815)

Harness: `scripts/qa/windows-perf-a11y/perf_windows.py`. It reuses the workload generator, the input script, the trace
contract and the evaluator of `qa/performance/driver.py` / `acceptance.py` unchanged and replaces the Linux-only parts:
direct launch of `rustphp.exe` on the runner's desktop session (1920×1080), two logical CPUs for the IDE and its children
(affinity, BELOW_NORMAL priority), process identity and birth from the Windows process (trace PID = started process,
executable SHA-256), memory as working set of the IDE and its descendants (50 ms samples; private bytes recorded too).

Renderer: hosted runners have no GPU and only the GDI generic OpenGL 1.1, which the IDE cannot use, so the workflow
puts Mesa 26.3.1 `opengl32.dll` (llvmpipe) next to the executable. The IDE reports `llvmpipe (LLVM 23.1.6, 256 bits)`,
OpenGL 4.6: a software renderer, as in the Linux software runs. **No hardware-GPU and no real-hardware measurement.**

Results of the two full plans (three standard `native10k` runs of 90 s, two standard `memory100k` runs of 110 s, one
`largefile`, one extended `--cancellation-edits 300` run per stage). Values are run 1 / 2 / 3.

| Check (target) | native10k, EPYC 9V74 (48989054584) | native10k, Xeon 8573C (48992491973) | memory100k, EPYC 9V74 | memory100k, Xeon 8573C |
|---|---|---|---|---|
| Typing p95 (< 16 ms, 57 samples) | 7.7 / 7.6 / 10.9 ✔ | 21.9 ✘ / 9.5 ✔ / invalid (9 samples) | 23.5 / 37.6 ✘ (median 7.1 / 6.8) | 23.6 / 42.7 ✘ |
| Typing p95, extended run (327 samples) | 7.5 ✔ | 10.6 ✔ | 9.4 ✔ | 26.6 ✘ |
| Completion popup p95 (< 100 ms, 137 samples) | 84.5 / 84.2 / 67.6 ✔ | 81.9 / 77.8 / 91.1 ✔ | 41.6 / 47.2 ✔ | 103.1 / 107.5 ✘ |
| Cancellation p95 (< 100 ms), extended run | 6.2 ms, 34 samples ✔ | 8.3 ms, 29 samples ✔ | 3.5 ms, 10 samples ✔ | 7.9 ms, 21 samples ✔ |
| Peak working set (< 1 GB) | 260–265 MB ✔ | 264–266 MB ✔ | 653–655 MB ✔ | 651–655 MB ✔ |
| Cold start (< 2 s) | 236–609 ms ✔ | 409–559 ms ✔ | 305–1,151 ms ✔ | 384–1,248 ms ✔ |

Watcher delivery (5–90 ms), Power Save, Invalidate Caches, background indexing, virtualization, renderer and process
identity pass in every run; `largefile` passes in both plans. Standard runs give 1–8 cancellation samples (3.5–8.8 ms).

Reading the misses:
- `memory100k` typing: the median is 7 ms; three or four of the 57 typing frames take 17–140 ms, and they coincide with
  the background index being published. Indexing 100,000 files takes 20 s on the two runner CPUs, and the re-index
  after one external file change takes 14 s ("103187 files (1 scanned) in 14.2 s"), so both land inside the typing
  phase. With 57 samples, three such frames decide the p95.
- The Xeon run is slower across the board (popup p95 103–108 ms on `memory100k`, typing 21.9 ms in one `native10k`
  run): the runner model changes between dispatches and the two IDE CPUs are hyperthreads of shared cloud cores.
- One `native10k` run (48992491973, run 3) reached every script step but recorded only 9 typing frames: the editor did
  not hold the keyboard focus for most of the typing phase. Not reproduced in the 13 other runs; cause not identified.

So on hosted runners: cold start, memory, cancellation, watcher and the functional checks meet the targets in every
run; typing and popup latency meet them on `native10k` in 4 of 5 valid standard runs and both extended runs and miss on `memory100k` in the standard
runs. A measurement on real Windows hardware (and a hardware GPU) is still outstanding.

### Finding 1 (fixed): every frame cloned and sorted all changed files

The first run generated the workload inside the repository checkout, so all 10,000 / 100,000 files were untracked
files of that repository. Typing p95 was 375–425 ms (`native10k`) and 1.4–2.7 s (`memory100k`), the script did not
finish. UI-thread stack samples (non-invasive `cdb`, 40 samples) showed 30 of 40 in a `Vec<PathBuf>` sort inside
`IdeApp::ui`: the Find in Files "changed files" list was rebuilt (clone, sort, dedup of every path with a VCS status)
on every frame, and the coverage panel cloned the same set. Path comparison parses components on Windows, so the cost
is far higher than on Linux. Fix (`6c02c83f`, `crates/rustphp-ui/src/app/changed_files.rs`, unit test
`lists_are_rebuilt_only_for_a_new_snapshot_or_other_modified_buffers`): both lists are derived once per VCS status
snapshot / set of modified buffers. With the workload still inside the checkout (run 48992042106): typing p95
117 / 41 ms (median 6.4 ms), the script completes, popup p95 101–103 ms. Other per-frame work still grows with the
number of changed files (scope context, Git panel), so a repository with 10,000 untracked files remains over the
typing target on Windows. The evidence runs above keep the workload outside any repository, as on Linux.

### Finding 3 (fixed, branch `fix/win-index-publish-hitch`): index republished ~10 times per run, re-index of one file 10–14 s

Run 48992491973 (`memory100k`) rebuilt the PHP index about ten times. The triggers were the IDE's own writes
(`config\settings.json`, `.rustphp\workspace.json`, `.rustphp\tasks.json`): every watcher burst started a full walk of
the roots (2.5 s with nothing scanned; 10–14 s with one file scanned, 8–11 s of it the synchronous cache save) and
every result was published as a new generation, after which the UI thread dropped and rebuilt its derived state.

Fixes (unit tests in `rustphp-index`, `rustphp-ui::php_index`, `rustphp-vcs`):

- Watcher paths are refreshed directly (`PhpIndex::update_paths`); paths no root lists start no job; a walk that
  finds nothing changed publishes nothing; the cache is saved by a separate hidden task (`3c6b6f56d`, `8328980c7`).
- Index snapshots share their file entries (`Arc<PhpFile>`), so a refresh copies pointers, not 100,000 files
  (`a5bd01c8b`); the subtype graph is built in the refresh job, the active editor's parse survives a new generation
  and the old semantic database is freed off the UI thread (`d4602454f`, `f13d7248c`).
- VCS status: an unchanged refresh keeps the previous map (built outside the lock the UI reads every frame); the Git
  panel, the changed-files lists and the scope context are not re-derived for it (`d4602454f`, `b5e4869d5`).
- The automatic PHP language-server start resolved its command line (a `PATH` walk) on the UI thread, again every
  30 s while no server is installed: 50–300 ms of a frame on Linux. Now resolved on a background thread (`28a56cefc`).
- `slow_frame` trace rows name the part of the frame that ran (`adb2575bd` and later trace commits).

Run 49007549389 (commit `28a56cefc`, same runner type, AMD EPYC 9V74, standard plan + cancellation runs):

| Check | Before (48989054584 / 48992491973) | After (49007549389) |
|---|---|---|
| Index publications per `memory100k` run | ~10 | 3 (initial, 2 × one changed file) |
| Re-index after one changed file, 100k | 10–14 s | 0.44–0.67 s (2.4 s once, while the initial save ran) |
| Re-index after one changed file, 10k | – | 40–87 ms |
| `memory100k` typing p95 | 23.5–42.7 ms | 8.3 ms ✔, 21.5 ms ✘ (cancellation run 7.9 ms ✔) |
| `memory100k` popup p95 | 103–108 ms on the slower (Xeon) runner | 67.1 / 68.0 ms ✔ (EPYC runner; the Xeon runner type was not drawn again) |
| `memory100k` peak working set | – | 528–539 MB |
| `native10k` typing p95 | – | 7.9, 5.6 ms ✔, 16.2 ms ✘ |
| `native10k` popup p95 | – | 55–62 ms ✔ |

Still missing: one of two `memory100k` runs and one of three `native10k` runs are over the typing target. The slow
typing frames there (3 of 56–57, 16–39 ms; 64 and 38 ms in the passing run) no longer coincide with an index
publication: their `slow_frame` rows attribute the time to drawing the editor area (`editor_area` 22–93 ms), not yet
diagnosed. Not measured on Windows after these fixes: the workload inside the checkout (10,000 untracked files).
On Linux (2 pinned CPUs, llvmpipe) `native10k` inside a Git repository went from 24 to 5 slow frames per run (the
13–20 ms `git` / `sync_search` frames on every status refresh are gone), typing p95 5.3–12.5 ms; `memory100k`
typing p95 6.6 ms, popup p95 74 ms, peak 625 MB (793–850 MB before).

### Not covered
Hardware GPU, real hardware, the `million` stage (not a GUI stage; unchanged code), shared indexes, freeze-detector
fixture.

## NVDA (row 828)

Harness: `scripts/qa/windows-perf-a11y/nvda_acceptance.py`, the Windows counterpart of
`qa/accessibility/orca_acceptance.py`. `Get-Nvda.ps1` downloads the current NVDA release (2026.3.2) and makes a
portable copy; NVDA runs with a private configuration, debug logging and the "silence" synthesizer (the runner has no
audio device). **Spoken output is asserted on the speech sequences NVDA sends to its synthesizer** (`Speaking [...]`
log records); no audio was rendered or listened to. The IDE (release build, AccessKit → UI Automation) is driven with
real keyboard input (SendInput); the UIA focus, patterns and tree are read with a UIA client.

Final run 48992491973: **66/66 steps pass**, 193 utterances, 109 UIA nodes, 0 unnamed interactive nodes.

| Area | Spoken by NVDA |
|---|---|
| Startup / editor | "project – …\main.php – RustPHP window", "Source editor: main.php grouping" |
| Caret moves | "Line 2, column 1. Editable. 1 caret. Line context: function greet(string $name): string"; column moves; after typing "Line 9, column 7 … Line context: echo 1" |
| Project tree (Alt+1, Up/Down, Enter) | "level 1 main.php", "util.php level 1"; Enter: "Source editor: util.php grouping" |
| Editor tabs (Alt+Left/Right) | each switch announced with the caret line |
| Settings (Ctrl+Alt+S) | "Settings window", "edit 🔍 Search settings blank"; "Accessibility toggle button … pressed"; live-region notification "Information: Accessibility notification test"; "Language combo box System default (English)"; Shift+Tab stays inside the dialog |
| Go to Line (Ctrl+G) | "Go to Line:Column window", "edit blank"; Tab / Shift+Tab trapped; Escape returns to the editor |
| Menus (F10, Alt+F, arrows, Escape) | "File expanded Alt+F" (run 48980416000; when the focus reaches the first entry quickly NVDA speaks only "New Project…"), "New File… Ctrl+Alt+Insert", "Save Ctrl+S", "Manage IDE Settings collapsed" → Right "expanded, Settings for New Projects…" → Left/Escape back; "File collapsed Alt+F"; second Escape returns to the editor |
| Editor text | UIA Text pattern: `<?php`, `const VALUE = 42;` by line; words `<?`, `php`, `const`, `VALUE`, `=`, `42`, `;`. NVDA object navigation (NVDA+numpad 2) reaches "Text of util.php, lines 1 to 3 of 3 document"; the review cursor reads "<?php", "const VALUE = 42;" |

### Finding 2 (fixed): no shortcuts and no expanded/collapsed state on Windows

In the first run NVDA spoke "Save" without its shortcut and "Manage IDE Settings" without a state: accesskit_windows
0.32.1 exposes neither `UIA_AcceleratorKeyPropertyId` / `UIA_AccessKeyPropertyId` nor the ExpandCollapse pattern (the
AccessKit nodes carry both; the Linux adapter was patched for the same reason). Fix: vendored
`vendor/accesskit_windows` 0.32.1+rustphp.1 (`36345903`, `64753bc7`; see its RUSTPHP-PATCH.md). The accelerator is
exposed for command roles only; with it on every node NVDA repeated the context-menu key on each tree row
("main.php Ctrl+Alt+F10").

### Observations (not fixed)
- Typed characters are not echoed one by one in the editor with NVDA's default typing echo ("only in edit controls"):
  the editor is exposed as a group with a live region, not as an edit control. Each keystroke is announced through
  the caret line ("Line 9, column 2 … Line context: e"). Search fields and dialogs echo normally.
- Right/Left between top-level menus announces the first entry ("Emacs collapsed") but not the menu name.
- The review cursor starts on the editor group; the source text is one object-navigation step away (its Document child).
- Not checked on Windows: Narrator, the Windows contrast themes, a real synthesizer/audio path.

## 2026-12-12 — editor as an edit control (typed-character echo)

Branch fix/a11y-editor-edit-control: the editor is a UIA Edit control with the Text pattern on the focused element
(text runs and selection on the editor node, `SetTextSelection` supported), not a group with a Document child.
Run 49011918244 (NVDA 2026.3.2, binary built by run 49005479191 at 20551a387): 192/192 steps; repeated on the final
code (run 49013889050 at 2c493940c): 192/192.

| Area | NVDA speech |
|---|---|
| Focus | "Source editor: main.php edit <?php" |
| Line, character, word moves | "function greet(string $name): string"; "p"; "function", "left paren" |
| Jump (Ctrl+End) | "blank", then "Line 8, column 1" (live region) |
| Typing `echo 1` | "e", "c", "h", "o", "space", "1" with NVDA's default echo (edit controls only); completion popup announcements interleave |
| BackSpace | "1" |
| Review cursor (numpad 8/9/7) | "<?php", "const VALUE = 42;", "blank", back up to "Top" — no object navigation needed |

The limitation "typed characters are not echoed in the editor" above no longer applies.
