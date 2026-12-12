# Windows packaging, product identity and built-in preview — rows 93, 808, 809, 682 (+ 488) — 2026-12-12

Host: GitHub-hosted `windows-2025` runner (Windows Server 2025 Datacenter 10.0.26100, interactive desktop
session, elevated user, no GPU driver). Nothing RustPHP-built was run on the WSL host.
Workflow `.github/workflows/accept-windows-pack.yml` (manual dispatch, branch `verify/accept-windows-pack`):

- **build** job: toolchain 1.99.1, `cargo build --locked --release --target x86_64-pc-windows-msvc` of
  `rustphp` (`native-web-preview`) and the acceptance helpers in one invocation, then the release recipe
  unchanged: `packaging/windows/build.ps1` (portable zip + Inno Setup 6 installer), `build-msi.ps1` (WiX 5.0.2),
  `build-msix.ps1 -TestSign`. Result stored as the `windows-pack` artifact (~30 min with a warm cache).
- **accept** job: `scripts/qa/windows-pack/Run-CiChecks.ps1` plus the existing `qa/windows` scripts
  (`check-native-icon.ps1`, `run-windows-acceptance-2.ps1 -Gui`, `run-msix-acceptance.ps1 -Gui -MachineCert`,
  `run-php-acceptance.ps1`) from the dispatched ref. `-f pack_run_id=<run>` re-checks an earlier pack without
  rebuilding (~5 min).

Final run: **48987633146** at dcbfee6 — build and accept green, **26 pass, 0 fail, 1 skip** (the skip is the
Authenticode status, see "Blocked"). Sub-scripts: pack 2 88 PASS / 0 FAIL / 1 SKIP (optional Python helper not in
the pack), MSIX 27/0, native PHP 14/0. Earlier runs: 48974405938 (first, 14 failures: findings below),
48979536150, 48980382610, 48983603748, 48987102475 (26 pass on the pack of 48983603748).
Artifacts `windows-pack-results` (30 days): `ci-results.md/json`, the sub-script summaries, install logs, PNGs.

## Results (run 48987633146)

| Row | Check | Result |
|---|---|---|
| 808 | Release recipe output | portable zip 55 MB, `-setup.exe` 38.6 MB, `.msi` 43.8 MB, `.msix` 54.7 MB + test-signed copy |
| 93 | PE icon resources of the packed `rustphp.exe` (`check-native-icon.ps1`) | RT_ICON, RT_GROUP_ICON, large + small extraction PASS |
| 93 | Explorer artwork: the shell's own image of `rustphp.exe` (`IShellItemImageFactory`, 256/48/32/16 px) against the frames of `packaging/windows/rustphp.ico` | mean channel difference 2.2 / 8.1 / 14.2 / 18.7 of 255 (limit 25; a wrong icon scores ~100); PNGs inspected: the RustPHP logo at every size |
| 93 | Version resource (new) | ProductName/FileDescription `RustPHP`, CompanyName `RustPHP contributors`, FileVersion `0.1.0`, OriginalFilename `rustphp.exe` |
| 93, 808 | Portable: `rustphp --verbose --version`, `pstorm.cmd` | `RustPHP 0.1.0`, `install: portable`, `updates: RustPHP`; shim prints the same |
| 93, 809 | Command-line output through `cmd.exe` (pipe, `> file`, `pstorm.cmd`, `start /wait /b`) and PowerShell | all print the version (after the fix below) |
| 93 | Real IDE window from the portable zip: startup splash, editor, `--action About` | closes itself, exit 0; desktop captures and IDE screenshots inspected: splash with logo/name/tagline, title bar and taskbar icon, About "RustPHP 0.1.0 … x86_64-pc-windows-msvc … Embedded web preview: enabled", no inherited-product leftovers |
| 682 | WebView2 built-in preview (runtime 158.0.4370.61) in the real IDE, `--action WebPreview.Open` | page from the preview host rendered (desktop capture inspected: styled page, "JavaScript ran: 6 x 7 = 42 in Edg/158.0.0.0"), JS + CSS beacon with an `Edg/` user agent, title reaches the tool window, same-origin link followed, cross-origin navigation refused (IDE log + second page still alive), profile data in the IDE's system folder and not beside the exe, window closes itself, no `rustphp`/`msedgewebview2` process left |
| 682 | Configured browsers through the launch planner and launcher session, headless | Edge, Chrome, Firefox: detection equals App Paths, page + JS + CSS loaded, URL passed as one argument, Stop ends the process tree; Open URL with spaces/option-like query; `javascript:`/credential/control-character URLs refused |
| 808, 809 | MSI built from `rustphp.wxs` by pack 2: ICE validation, tables, feature tree, install with features off, full install, uninstall | all PASS; associations/PATH/context menu belong to their features; registry and PATH identical after uninstall |
| 808, 809 | The MSI the release recipe built: `msiexec /i … /qn` (associations, context menu, PATH), `/x` | `rustphp.exe` + `pstorm.cmd` installed, `install: msi`, Explorer's "Open with" offers RustPHP for `.php .phtml .twig .json`; uninstall leaves no registry entry, PATH entries as before |
| 808, 809 | Inno Setup installer, `/VERYSILENT /CURRENTUSER`, every task on | uninstall entry `RustPHP / RustPHP contributors / 0.1.0`; ProgIDs `RustPHP.php/.phtml/.twig/.json` with the quoted open command, OpenWithProgids, Default-apps capabilities; `.php` default handler untouched |
| 809 | "Open with RustPHP" as Explorer computes it (`SHAssocEnumHandlers`) | RustPHP offered for `index.php`, `welcome.blade.php`, `view.phtml`, `base.html.twig`, `composer.json`; the ProgID icon renders as the logo; the registered command opened `welcome.blade.php` in the IDE (capture inspected: Blade file open, exit 0) |
| 809 | Context menu, App Paths | "Open Folder as RustPHP Project" (folder + background), "Edit with RustPHP", `App Paths\rustphp.exe` |
| 93, 809 | PATH launchers in a fresh environment | `where rustphp` / `where pstorm` resolve to the install folder (listed once in the user PATH); `rustphp --verbose --version` → `install: installer`; `pstorm --version` prints |
| 808, 809 | Inno uninstall | exit 0, folder gone, no registry entry left, user PATH exactly as before |
| 93, 808, 809 | MSIX test-signed with a throw-away certificate (subject = manifest Publisher), `Add-AppxPackage` | installed under WindowsApps, status Ok; `.php/.phtml/.twig/.json` declared, no Python types; `rustphp.exe` execution alias resolves; `install: msix`, `package-identity: yes`, `updates: Microsoft Store`; the IDE window opens under package identity and closes itself; removal leaves no alias, certificate removed |
| 93, 809 | Store MSIX | unsigned, identity `RustPHP.RustPHP.Placeholder` / `CN=RustPHP Placeholder Publisher` (placeholders) |
| 488 | Native Windows PHP (runner's PHP 8.5): `run-php-acceptance.ps1` | 14/0 |

## Bugs found and fixed (branch verify/accept-windows-pack)

1. **Redirected command-line output was lost** (86a0e4414). The release `rustphp.exe` is a GUI-subsystem program;
   started by `cmd.exe` (a pipe, `rustphp --version > out.txt`, a batch file, and always through the
   `pstorm.cmd` shim) it inherits the redirected handles without `STARTF_USESTDHANDLES`, and
   `AttachConsole(ATTACH_PARENT_PROCESS)` then replaced them with console handles: exit 0, nothing printed
   (run 48979536150: five of six capture variants empty; only PowerShell's own redirection worked).
   `rustphp_cli::attach_parent_console` now skips attaching when both output streams work and puts working
   handles back after attaching. Verified natively: all six variants print.
2. **No version information in `rustphp.exe`** (dcbfee6b3): Explorer Details, Task Manager and "Open with" fell
   back to the file name. `crates/rustphp/build.rs` adds a VERSIONINFO block beside the icon (rc.exe, llvm-rc
   and windres); `scripts/distribution-fixtures.py` asserts it; checked natively.
3. `qa/windows/run-windows-acceptance-2.ps1`: the "catalogue not touched" check always failed when the optional
   Python helper was absent (variable assigned only inside the helper branch) (00f88df91).
4. WebView2 preview check extended (helper `windows_browser_acceptance`, cf8a06345, 8c9bb8c8d): the page follows a
   same-origin link and its second page attempts a top-level navigation to another origin. The IDE logs
   refused navigations (`web preview: refused navigation to another origin: …`).

## Findings not fixed

- **No software rendering on Windows.** On a machine whose OpenGL is below 2.0 (the runner: Microsoft's GDI
  renderer, 1.1; also some VMs/RDP hosts) every window-opening start fails: `egui_glow requires opengl 2.0+`,
  exit 2. The "restarting with software rendering" fallback only sets `LIBGL_ALWAYS_SOFTWARE`, which means
  nothing on Windows. The acceptance run installs Mesa llvmpipe 26.3.1 (mesa-dist-win) as the system OpenGL
  driver and beside the unpacked exe; RustPHP then runs normally. A product fix needs a decision: ship Mesa's
  `opengl32.dll` as an optional fallback, or add a second renderer.
- **WebView2 sends the refused navigation's request.** The host's refusal (NavigationStarting → Cancel) is
  honoured — the document stays, the IDE shows/logs the refusal — but the other origin still receives one GET
  with `Sec-Fetch-Mode: navigate` (WebKitGTK sends nothing). No new capability for a page (a subresource
  request reaches the same address), so the acceptance criterion is "refused and document kept"; the request is
  printed as a note. A `WebResourceRequested` filter could suppress it if wanted.
- Toolbar icons are empty squares in the capture taken 1 s after start (under the splash); complete in the later
  captures. Cosmetic, software renderer.
- The runner's desktop is 1024x768; the workflow switches to 1920x1080 so the whole window is captured.

## Blocked (needs the user's accounts / hardware)

- Real Authenticode signing identity (exe, installers: `NotSigned`), MSIX Partner Center identity and Store
  signing: placeholders remain.
- Production update/crash/feedback endpoints.
- Hardware-GPU rendering on Windows and Windows on Arm (`windows-11-arm`, arm64 packages) were not run.
- NVDA, WSL debugging and performance on Windows belong to other workflows.
