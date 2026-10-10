# Handoff: continuing RustPy

RustPy is a clone of rustphp PyCharm written in Rust (egui/eframe 0.36). The goal is
**"Create a clone of rustphp PyCharm using Rust: start with a roadmap.md listing every
PyCharm feature, then work through each feature."** `roadmap.md` (added in `c0c3182`) is
that list. This file tells the next agent where the work stands and how to continue it.

## Where things stand (2026-10-10)

- `main` is green: `cargo clippy --workspace --all-targets -- -D warnings` is clean and
  `cargo test --workspace` passes. It is pushed to `origin` (`git@github.com:themuddfamily/rustpy.git`).
- Roadmap: **70 items done `[x]`, 219 partly done `[~]`, 2 not started `[ ]`** (both `[ ]`
  lines only point at §6 items that are themselves `[~]`). The newest entries of the
  "Status log" at the end of `roadmap.md` describe what landed recently.
- Two feature branches are **not merged** (see "Next steps" 1 and 2). They are on `origin`
  as `unmerged/git-remotes-push-dialog-rename-preview` and
  `unmerged/file-templates-fonts-external-tools`.
- Several merged branches never finished their adversarial review. Their open findings are
  in `docs/review-backlog.md`.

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
   Sub-agents should run on the strongest model. Parallel branches that reimplement the same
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

### 1. Merge `unmerged/git-remotes-push-dialog-rename-preview`

Local branch: `worktree-wf_3c332952-e29-2`. It adds a PyCharm-style Push dialog, Git ›
Manage Remotes, background clone with cancel, a git ask-pass helper (`GIT_ASKPASS`/
`SSH_ASKPASS` prompts forwarded to the IDE), a configurable git executable
(`rustpy_vcs::git_program()`), and the Rename dialog with a Refactoring Preview (dynamic
usages, comment/string occurrences, conflicts).

`git merge worktree-wf_3c332952-e29-2` conflicts in 9 files. Recommended resolution:

- `crates/rustpy-semantic/src/usages.rs`: keep both sides' helpers (main's
  `class_attribute`/`generated_init_field`/`related_classes` **and** the branch's
  `member_owner`). In `rename_using`, keep main's checks (`check_identifier`,
  `rename_check(..).check(new_name)`, `check_rename_target`) and its cancellable `search(..)`,
  and add the branch's `RenameOptions`/`RenameConflict`/`RenamePlan`/`rename_plan`. Keep
  both sets of tests.
- In-place rename: main's engine (`app/inplace_rename.rs`, also used for names introduced by
  refactorings) stays. Take the branch's Rename **dialog** and preview from
  `app/rename_ui.rs`, make `open_rename` `pub(super)`, and call it from
  `inplace_rename_to_dialog()` and from the dialog fallback of `rename_at_caret()`. Delete
  the branch's own in-place code (`InplaceRename`, `begin_inplace_rename`,
  `revert_inplace_rename`, `inplace_rename_frame`, `finish_inplace_rename`, the
  `RenameProblems` dialog), or the method names clash. `app/background.rs` has its own
  background Rename (`start_rename`, `poll_rename`, `Dialog::Rename { name, error }`), which
  conflicts with the branch's `Dialog::Rename(Box<RenameDialogState>)`. Keep one dialog (the
  branch's) and port the background usage search into its `plan_rename` if it is slow.
- Git, `app.rs` and `git_panel.rs`:
  - Both sides added a `GitPanel` field named `jobs` (main: `Vec<Receiver<String>>`
    status lines; branch: `GitJobs` with a Git console tab). Rename the branch's field to
    `git_jobs` everywhere (`git_panel.rs`, `app/git_ops.rs`).
  - Both define `IdeApp::poll_git_jobs`. Rename the branch's.
  - `GitEvent`: take the union (main: `Push`, `Fetch`, `Update`, `Commit { push }`,
    `ForcePush`; branch: `Run(GitOp)`).
  - `Action::Push` should open the Push dialog, as Ctrl+Shift+K does in PyCharm. The Git
    tool window's Push button can keep main's background push.
  - Update Project and the Branches dialog stay main's.
  - Add the branch's `GitFetch` and `ManageRemotes` actions.
- `crates/rustpy/src/main.rs`: keep main's CLI `main()` (`rustpy_cli`) and call
  `rustpy_ui::askpass_helper_main()` first, before the `lsp` branch. In
  `crates/rustpy-ui/src/lib.rs`, keep main's `run()` and add the branch's
  `askpass_helper_main`.
- `crates/rustpy-vcs/src/lib.rs`: take the union of modules and re-exports (`merge_text`,
  `workflow`, `job`, `push`).
- `app/project_dialogs.rs`:
  - keep main's `NEW_PROJECT_GITIGNORE` and use the branch's `git_program()`;
  - Clone dialog: use the branch's background clone and keep main's focus on the URL field;
  - keep both test modules.
- `app/settings_ui.rs`: keep main's Version Control page and add the branch's hover text on
  "Confirm before push".

Then run clippy and the tests, and do a smoke check of Ctrl+Shift+K and of Shift+F6 twice
(in place, then the dialog).

### 2. Merge `unmerged/file-templates-fonts-external-tools`

Local branch: `worktree-wf_026e48ee-cd1-2`. It adds:
- File and Code Templates (settings page, Save File as Template, New from Template, the
  `rustpy-templates` engine);
- editor and UI font families;
- External Tools that run their program directly, with no shell script;
- grouped tool menus;
- shortcut changes stored per keymap preset.

About 50 conflict hunks. It reimplements things main changed since, so pick one model for
each area:

- **Keymap**: keep main's model, because plugins depend on it:
  - presets and plugin keymaps come from `Keymap::from_bindings`, with `km.base` as the
    preset default and `plugin_host::keymap(name)`;
  - the recorder is `capture_shortcut_keys`.
  The branch's `overrides_from`, `apply_overrides`, `switch_keymap` and
  `ShortcutOverrides` are an alternative design. Port per-preset storage onto main's model,
  or drop it.
- **Project view**: keep main's keyboard handling (`TreeKey`, `take_tree_input`,
  `ProjectTree::has_focus`, `request_focus`) and the Project Structure marks. Drop the
  branch's `takes_action`, `queue_action` and `set_dialog_open`.
- **External Tools**: adopt the branch's direct execution, which avoids shell injection.
  Keep plugin-contributed tools (`plugin_host::external_tools_menu`) and main's macro values
  (`plugin_host::tool_macro_values`).
- **File templates**: adopt the branch's engine and settings page. Feed plugin-contributed
  templates (`plugin_host::render_file_template`, `file_name_for`, `default_file_name`)
  into it, so New File and the Project view's New menu use one path.
- **Fonts**: keep main's `theme::install_fonts` plus `i18n::init` (CJK fallback fonts found
  on demand) and add the branch's font-family choice on top. `fonts::start` must not drop
  the i18n fallbacks.
- Rerun/Stop come from main's `app/run_launch.rs`; Reopen Closed Tab is main's
  `reopen_closed_tab()`.

Its last review found these problems, and they are still open:
- a Project-scheme draft survives closing Settings or the project and is saved to the wrong
  store;
- nested `#if` blocks have no depth limit (stack overflow from a project's template);
- the template budget counts bytes, not scanning work (UI freeze);
- Save silently replaces another template with the same name;
- `.gitignore` template patterns are anchored to the root (`**/.rustpy/*` is needed);
- `.yml`/`.htm` are refused by the YAML/HTML templates.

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
  branches named `worktree-wf_*`. Everything in them is merged, except the two branches
  above. Build output in them was deleted to free disk space (cargo `target` folders reach
  5–20 GB each). Remove worktrees you no longer need with
  `git worktree remove --force <path>`, then `git worktree prune`.
- `docs/review-backlog.md` and the status log in `roadmap.md` are the running record. Keep
  them current when you merge.
