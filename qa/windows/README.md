# Windows acceptance packs

Hand-run checks of RustPHP's Windows-only behaviour on a real Windows 10/11 host.
Each pack is a folder with cross-built helper executables and a PowerShell
script. The script computes the expected answer from Windows itself (registry,
`py`, the browsers, Windows Installer), runs RustPHP's real code through the
helpers, prints `PASS`/`FAIL`/`SKIP` lines and saves a summary and a JSON
report next to itself. Nothing persistent changes outside the script's own
temporary folder, which is deleted at the end.

Run from a normal (non-admin) PowerShell window in the pack folder.

## PHP-only pack

`assemble-php-pack.sh <output directory>` builds the current GNU portable PHP-only
application and `windows_php_acceptance.exe` with the shared Cargo target. Run
the assembler under the shared lock, two-core affinity and reduced priority at
final verification. It never executes a Windows binary under WSL.

On native Windows, select an installed, trusted PHP CLI interpreter:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\run-php-acceptance.ps1 -Php C:\php\php.exe
```

The script checks pack hashes, native application identity and icon resources,
PHP-only project discovery, probe results against PHP itself, the first PATH candidate,
format dry-run/write/idempotence on a project path containing spaces and Unicode,
PHP lint of the result, and native syntax diagnostics in SARIF. It opens no GUI,
installs no packages and changes no registry settings. Only the selected PHP
interpreter is executed. Configuration and cache data stay in a temporary
directory; `-KeepTemp` retains it for diagnosis. Send back
`php-acceptance-summary.txt` and `php-acceptance-report.json`.

This pack does not verify MSI/MSIX installation, WSL/container/SSH transports,
debugger engines, browser preview or visual artwork. The older packs below
retain Python interpreter scenarios for explicit Python-enabled builds.

## Pack 1: interpreter discovery

`run-windows-acceptance.ps1` + `windows_acceptance.exe`
(`crates/rustphp-project/examples/windows_acceptance.rs`): Windows registry
(PEP 514), `py` launcher and WSL distribution discovery and probing.

    powershell -ExecutionPolicy Bypass -File .\run-windows-acceptance.ps1

## Chromium launch diagnostic

Files: `run-chromium-diagnostic.ps1`, `windows_chromium_diagnostic.exe`
(`crates/rustphp-ui/examples/windows_chromium_diagnostic.rs`); assembled alone
by `qa/windows/assemble-chromium-diagnostic.sh <dir>` and also part of pack 2.

    powershell -ExecutionPolicy Bypass -File .\run-chromium-diagnostic.ps1

Launches Edge and Chrome headless (throw-away profiles under `%TEMP%`) in
several ways: plain `CreateProcess` without a job (also with
`--do-not-de-elevate` and with the ConPTY `TERM` variables), the external-tool
`ProcessOwner` job, the Run tool's Program session with and without
"Emulate terminal" (ConPTY), kill-on-close jobs with and without
`JOB_OBJECT_LIMIT_BREAKAWAY_OK` that survive the first process's exit, and the
launcher session that Open in browser / Open URL use. For each it records the
page request and JavaScript beacon, the first process's exit code and time,
every process of the run (by parent and by profile folder) with its job
membership, and the tail of `chrome_debug.log`; everything is ended
afterwards. `-Browsers edge`, `-Modes plain,launcher`, `-Timeout 30` and
`-KeepTemp` narrow or extend it. Send back `chromium-diagnostic-summary.txt`
and `chromium-diagnostic-report.json`.

## Pack 2: Add Interpreter flows, Web Browsers and Preview, MSI

Files: `run-windows-acceptance-2.ps1`, `run-chromium-diagnostic.ps1`, `windows_interpreter_acceptance.exe`
(`crates/rustphp-project/examples/windows_interpreter_acceptance.rs`),
`windows_browser_acceptance.exe`
(`crates/rustphp-ui/examples/windows_browser_acceptance.rs`),
`windows_chromium_diagnostic.exe`, the release
`rustphp.exe` (its PDB only with `INCLUDE_PDB=1`), `rustphp.wxs`, `THIRD-PARTY-NOTICES.txt`,
`pack-info.txt`.

    powershell -ExecutionPolicy Bypass -File .\run-windows-acceptance-2.ps1
    powershell -ExecutionPolicy Bypass -File .\run-windows-acceptance-2.ps1 -Gui -Distro Ubuntu

| Option | Effect |
| --- | --- |
| `-Python C:\Python314\python.exe` | base interpreter for new environments (default: that path when it exists, else the `py` default) |
| `-Distro <name>` | also add the WSL distribution's `python3` through Add Interpreter › WSL |
| `-Gui` | also open the real RustPHP window for about 20 seconds (it closes itself) to check the WebView2 built-in preview |
| `-SkipMsiInstall` | build and validate the MSI, do not install it |
| `-KeepTemp` | keep the temporary folder |

Send back `windows-acceptance-2-summary.txt` (and `windows-acceptance-2-report.json`).

### What it checks

1. **Add Interpreter** (everything through `environment_manager::Task`, the
   backend of the dialog's Create / Select / Reload buttons, and its
   `Registry` catalogue):
   Virtualenv › New with "install requirements" (an offline wheel generated by
   the helper) in a project folder whose name has a space and a non-ASCII
   letter; `Scripts\python.exe`, `pyvenv.cfg`, the installed package, `pip
   --version` and `pip show` checked by running the new environment's Python
   directly; Virtualenv › Existing; every discovered system Python selected
   as an existing interpreter (version compared with the interpreter's own
   answer); the `py` launcher as the base interpreter; "Inherit global
   site-packages"; refusal of an existing location; a missing base
   interpreter; Cancel while `python -m venv` runs (no process left); uv ›
   New when `uv` is on PATH; WSL with `-Distro`; naming, project
   association, project SDK, rename and "Remove from configured list" in an
   isolated catalogue (your own `%APPDATA%\rustphp` is checked to be untouched).
2. **Web Browsers and Preview**: Edge/Chrome/Firefox detection compared with
   App Paths (HKCU/HKLM) and the install folders; "Open in browser": the
   real preview host serves a page that each installed browser loads headless
   through RustPHP's launch planner and launcher Run session (the page's JavaScript and
   stylesheet report back to a local listener); Stop ends the browser's
   process tree; Open URL passes an address with spaces and an option-like
   query as one argument; refused URLs; with `-Gui`, the real `rustphp.exe`
   opens the page in the WebView2 built-in preview
   (`--action WebPreview.Open`), the page reports back with an Edge WebView2
   user agent, and WebView2's data stays in RustPHP's system folder.
3. **MSI**: when `wix` is installed, builds the MSI from `rustphp.wxs` and the
   shipped `rustphp.exe` with the `WixToolset.UI.wixext` extension (a global
   copy matching the WiX version, otherwise `wix extension add` into the
   temporary folder only), runs ICE validation (`wix msi validate`), inspects
   the package tables through Windows Installer (per-user, associations,
   shortcut, the `Core` / `FileAssociations` / `ContextMenu` / `AddToPath`
   features, their `ASSOCIATE_FILES` / `CONTEXT_MENU` / `ADD_TO_PATH`
   conditions, which feature owns each resource, the feature-tree dialog).
   It then installs it per user into the temporary folder with
   `ASSOCIATE_FILES=0 CONTEXT_MENU=0`, checks rustphp.exe, the Start menu
   shortcut, PATH and the feature states, that your `HKCU\Software\Classes`
   PHP/PHTML/Twig/JSON keys (default values and all subkeys) are unchanged
   and that no RustPHP ProgId or context-menu entry was added, uninstalls it
   and checks everything is removed and the association snapshots are identical to
   before. A second, full install (associations and context menu on) runs
   only when no per-user PHP/PHTML/Twig association or RustPHP JSON OpenWith value exists; both are
   skipped (with the manual command printed) when a RustPHP installation
   already exists. An aborted run uninstalls the test MSI. Without WiX it
   prints SKIP and the install command:

       dotnet tool install --global wix --version 5.0.2

   (needs the .NET SDK: `winget install Microsoft.DotNet.SDK.8`).

### Building the pack (Linux/WSL, cargo-xwin)

    qa/windows/assemble-pack-2.sh <output dir>

Never run the Windows executables from WSL; copy the folder to Windows.

### Native Windows icon inspection

The Windows acceptance pack also includes `check-native-icon.ps1`. On a Windows PC,
run it from the extracted pack before starting the application:

    powershell -ExecutionPolicy Bypass -File .\check-native-icon.ps1

It loads `rustphp.exe` as resource data (never executes it), requires both `RT_ICON`
and `RT_GROUP_ICON`, and checks that Explorer can extract large and small icons.
Inspect the executable in Explorer at both icon sizes to confirm the logo visually;
resource checks alone cannot confirm artwork. Send back the PASS/FAIL output and
whether the Explorer icon matches the RustPHP logo. No Windows executable is run
under WSL.

## MSIX pack: Microsoft Store package

Files: `run-msix-acceptance.ps1`, `rustphp-<version>-windows-x64-test-signed.msix`,
`rustphp-msix-test.cer` (the throw-away self-signed certificate the package is
signed with; its subject is the manifest Publisher), `README.md`, `pack-info.txt`.

    powershell -ExecutionPolicy Bypass -File .\run-msix-acceptance.ps1
    powershell -ExecutionPolicy Bypass -File .\run-msix-acceptance.ps1 -Gui

| Option | Effect |
| --- | --- |
| `-Gui` | also open the real RustPHP window through the package for a few seconds (screenshot, then it closes itself) |
| `-MachineCert` | trust the certificate in `LocalMachine\TrustedPeople` (elevated PowerShell) when Windows rejects it from `CurrentUser\TrustedPeople` with 0x800B0109 |
| `-KeepInstalled` | leave the package and the certificate installed for manual checks (the removal commands are printed) |
| `-Package <path>` | test another `.msix` |

Sideloading a package needs its signer to be trusted. The script imports the
test certificate into `CurrentUser\TrustedPeople` (never into a root store),
installs the package for the current user with `Add-AppxPackage`, checks
`Get-AppxPackage` (version, status, `WindowsApps` location), the manifest as
Windows registered it (`.php`/`.phtml`/`.twig`/`.json` associations, no Python
file types, the
`rustphp.exe` app execution alias, `runFullTrust`), that `Get-Command rustphp`
finds the alias in `%LOCALAPPDATA%\Microsoft\WindowsApps`, and runs
`rustphp --verbose --version` through the alias: it must print
`install: msix`, `package-identity: yes` and `updates: Microsoft Store`
(RustPHP's own updater is off in Store installs). It then removes the package
and the certificate, checks the alias is gone and that the default values of
your `HKCU\Software\Classes\.py`/`.pyi`/`.ipynb` keys and the Explorer
`UserChoice` keys are identical to before (a package only offers RustPHP in
"Open with" and Settings › Apps › Default apps). It refuses to run when a
package with the same identity name is already installed. Send back
`msix-acceptance-summary.txt` (and `msix-acceptance-report.json`).

### Building the pack (Linux/WSL)

    qa/windows/assemble-msix-pack.sh <output dir>          # x64; add arm64 for arm64

It cross-builds `rustphp.exe` with cargo-xwin, packs it with makemsix
(`packaging/windows/build-msix.sh --sign`; `BUILD_MAKEMSIX=1` builds makemsix
first) and signs a copy with osslsigncode. Never run the Windows executables
from WSL; copy the folder to Windows.

Legacy pack 2 includes Python environment provisioning only when assembled with
`INCLUDE_PYTHON_HELPER=1`. That helper is built explicitly with
`--no-default-features --features python`; without it the Python scenario is
reported as skipped. MSI checks follow the PHP/PHTML/Twig ProgIDs (Blade uses
`.php`) and JSON OpenWith registration, preserve the JSON default application,
and separately compare existing Python associations before/after installation.
