# Windows-side WSL acceptance — rows 487, 489, 577, 683, 798 (+ 93, 682, 808, 833) — 2026-11-27

Host: the user's Windows 10.0.26300 PC running this WSL 2 distribution (`Ubuntu`, NAT networking). Windows
programs were started from bash through interop only (`powershell.exe -NoProfile -NonInteractive
-ExecutionPolicy Bypass -File …`, `cmd.exe /c`); console executables and CLI subcommands only — no IDE window,
nothing installed, no registry/firewall/profile changes. Distribution tools: PHP 8.4.28 CLI, Xdebug 3 for PHP
8.4 (`/usr/lib/php/20240924/xdebug.so`, installed but not enabled — loaded per run with
`-dzend_extension=xdebug.so`), Composer, Node/npm.

## Build and staging

```sh
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc \
       CC_x86_64_pc_windows_gnu=x86_64-w64-mingw32-gcc AR_x86_64_pc_windows_gnu=x86_64-w64-mingw32-ar
/tmp/rustpy-work/cargo.sh test --target x86_64-pc-windows-gnu -p rustphp-project -p rustphp-run -p rustphp-ui --lib --no-run
/tmp/rustpy-work/cargo.sh build --target x86_64-pc-windows-gnu -p rustphp          # debug rustphp.exe (CLI use only)
```

Staged in `C:\Users\Public\rustphp-acceptance` (rustphp.exe 556 MB, rustphp_project-tests.exe 96 MB,
rustphp_run-tests.exe 128 MB, rustphp_ui-tests.exe 558 MB; no MinGW runtime DLLs imported) with
`run-test.ps1` (one exact test, `--nocapture`, env below, output via `cmd /c … > log 2>&1`), `cli.ps1` (refuses
anything but `--version|help|format|inspect|diagnostics|completions`), `suite.ps1` and `check-native-icon.ps1`.
Environment for every run: `RUSTPHP_CONFIG_DIR`, `TEMP`, `TMP` inside the folder; `RUSTPHP_WSL_ACCEPTANCE=1`,
`RUSTPHP_WSL_SCRATCH=<folder>\scratch`, `RUSTPHP_WSL_DISTRIBUTION=Ubuntu`.

```sh
cd /mnt/c/Users/Public/rustphp-acceptance
powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File 'C:\Users\Public\rustphp-acceptance\run-test.ps1' \
  -Exe <exe> -Test <exact test path> -Log <name>
```

## Results

| Row | Test (Windows executable, exact name) | Result | What it proves |
|---|---|---|---|
| 487, 489 | rustphp_project-tests.exe `php::probe::tests::real_wsl_probe_and_mapped_runs` | PASS (after fixes) | probe through `wsl.exe --distribution Ubuntu --exec php` (8.4, cli, Xdebug via `-d`), valid state; Windows-side project mapped to `/mnt/c/Users/Public/…` from root and subdirectory with quoted args/`$HOME`; the same project through its canonical `\\?\C:\…` root; a guest write appears in the Windows project; a project inside the distribution opened as `\\wsl.localhost\Ubuntu\tmp\…` maps to `/tmp/…`; a missing distribution is reported invalid |
| 489 | rustphp_run-tests.exe `php::wsl_acceptance_tests::real_wsl_composer_install_writes_the_windows_project_autoloader` | PASS | `composer --version`/`composer install` in WSL through `InterpreterLauncher` (Composer tool-window path); `vendor/autoload.php` written into the Windows project; autoloaded class runs in Linux |
| 683 | rustphp_run-tests.exe `php::wsl_acceptance_tests::real_wsl_preview_serves_the_windows_project_on_windows_loopback` | PASS | `PreviewServer::start_remote` with the WSL interpreter (owned stdio relay, Windows `127.0.0.1` listener — no inbound firewall rule): Windows fetches `index.php`, rendered by PHP in Linux at `/mnt/c/…/index.php`; an edit saved on Windows is served after `note_saved` |
| 577 | rustphp_run-tests.exe `php::wsl_acceptance_tests::real_wsl_xdebug_targets_the_windows_host_with_the_ide_port_and_key` | PASS (partial row) | `debug_connection::command` for WSL: the script runs in Linux at its mapped path; the launch-time resolver picks the NAT default gateway, and Xdebug's own log shows `Connecting to configured address/port: 172.25.96.1:49317` (the Windows host, IDE port); planned command carries the IDE key |
| 798 | rustphp_ui-tests.exe `app::frontend_ui::tests::real_wsl_npm_runs_in_the_distribution_for_a_windows_project` | PASS | `bind_node_package_launch` with the WSL Node target → `wsl.exe --distribution Ubuntu --cd /mnt/c/… --exec npm …`: `npm install` writes `package-lock.json` into the Windows project; `npm run where` prints `linux|/mnt/c/Users/Public/rustphp-acceptance/scratch/npm-…` |
| 93, 808 | `check-native-icon.ps1 -Exe rustphp.exe` | PASS | RT_ICON, RT_GROUP_ICON, Explorer extracts large and small icons (1 group); loaded as data file, nothing launched |
| 808, 833 | `cli.ps1 --version` / `help` / `completions powershell` / `format` / `inspect … -format plain -v2` / `diagnostics --output …` | PASS | `RustPHP 0.1.0`; help text; PowerShell completer; a project path with a space and `ü` formatted (PSR-12) and inspected (undefined variable reported, exit 1 = error found, as documented); diagnostics archive written inside the folder |
| 833 | rustphp_project-tests.exe full lib suite (`suite.ps1`, no acceptance env) | 230 passed / 19 FAILED | Windows CI-leg sample: failures are tests that assume Unix absolute paths (`/p`, `/w/proj`, `/opt/python`, `/home/u/…`; not absolute on Windows) — `data_schemas::fixtures` ×2, `php::composer_autoload::tests::autoload_sections_are_read`, `php::container_exec::tests` ×3, `php::dev_environment_runtime::tests::discovery_uses_only_context_ps_and_inspect_contracts`, `php::model::tests` ×6, `php_config::xml::tests` ×2, `project::tests` ×3, `native_skeleton::portable_child::…descendant_output_after_parent_exit_is_retired_before_pipe_drain`. Not fixed here (test portability, separate task); the GitHub `windows-2025` leg would report them |

## Bugs found and fixed (branch verify/windows-wsl)

1. WSL interpreters had no path mapping for a project opened inside the distribution
   (`\\wsl.localhost\<distro>\…` or `\\wsl$\<distro>\…`): scripts ran with untranslated Windows paths. Now
   mapped to the Linux path when the distribution matches (or the interpreter uses the default) — d979bd5d.
2. Canonicalized Windows paths (`\\?\C:\…`, `\\?\UNC\…`, which `canonicalize` returns and the preview server
   uses for its root) produced no WSL mapping and did not match mappings of ordinary paths (`Path` compares the
   verbatim prefix as a different component): the mapping and `map_to_remote` now treat both spellings alike —
   d979bd5d, fe508cf8.
3. `rustphp-ui` lib tests did not compile for Windows (`std::os::unix::fs::symlink` in four fixture tests):
   a `symlink_dir_for_tests` helper (Unix `symlink`, Windows `symlink_dir`) — ffdf0619.

Unit tests for 1–2 run on every platform (`php::remote::tests::wsl_paths`,
`wsl_unc_paths_map_into_the_selected_distribution`; Linux: rustphp-project `remote` 23/0).

## Not verifiable without a GUI, admin rights or a firewall rule

- 577: an actual Xdebug session from WSL to a Windows listener (breakpoints, PHPUnit debugging). Under NAT the
  connection arrives on the Windows host's WSL interface, so a listening Windows process triggers a Windows
  Defender Firewall prompt on the desktop — not done. In mirrored networking mode the resolver picks
  `127.0.0.1` instead (unit-tested). The target address/port/key were verified from Xdebug's own log above.
- 683 / 682: opening the preview in a browser / the WebView2 preview pane and the IDE's Open in Browser
  routing (GUI); WebView2/WKWebView platform acceptance.
- 798: the IDE's npm tool window and registry banners (GUI); IDE Compose/SSH Node targets.
- 93 / 808: MSI/MSIX/Inno installation, file associations, Start-menu identity (installers not allowed);
  visual inspection of the icon in Explorer.

## Clean-up

- `C:\Users\Public\rustphp-acceptance` (1.3 GB: executables, scratch projects, logs, config/temp) deleted;
  `Test-Path` → False.
- The cross-build output `x86_64-pc-windows-gnu` (6.2 GB, created by this run in the routed build target)
  deleted; the distribution-side `/tmp/rustphp-wsl-acceptance` and Xdebug logs were removed by the tests.
- No processes left: the preview relay/`php -S` stopped with the test; the eight `wsl.exe ~ --distribution
  Ubuntu` processes on Windows are the user's own terminal sessions (started before this run) and were left alone.

## Full WSL → Windows debug session on a hosted Windows runner — row 577 — 2026-12-12

Workflow `accept-windows-wsl.yml` (manual dispatch) on `windows-2025` (Windows 10.0.26100, WSL 3.0.5.0,
kernel 6.18.58.1): `Ubuntu-24.04` installed as a **WSL 2** distribution (`wsl --list --verbose`: VERSION 2),
NAT networking (Windows side `vEthernet (WSL (Hyper-V firewall))` 172.19.96.1/20); PHP 8.3.6 CLI and the
distribution's `php-xdebug` package, disabled (`phpdismod`) and loaded per run with
`-dzend_extension=xdebug.so`; PHPUnit 11 as `phpunit.phar` in the project. The desktop's interactive
firewall approval is replaced by `New-NetFirewallRule` (inbound TCP from the private ranges; all three
firewall profiles enabled). Recipe: `scripts/qa/windows-wsl/provision-distribution.sh`,
`scripts/qa/windows-wsl/run-acceptance.ps1`.

Run 48980836527 (branch `verify/accept-windows-wsl`): PASS —
`cargo test -p rustphp-ui --lib -- wsl_interpreter_debugs_a_script_and_a_phpunit_test_from_the_windows_host`
(`app::php_debug_ui::acceptance_tests`, gated by `RUSTPHP_WSL_ACCEPTANCE=1` + `RUSTPHP_WSL_PHPUNIT_PHAR`;
1 passed, the run fails if the test is skipped):

- the IDE (`IdeApp`, Windows process) listens with external connections accepted and launches
  `wsl.exe --distribution Ubuntu-24.04 --cd /mnt/d/a/_temp/rustphp-wsl-scratch/… --exec sh -c …` for a
  Windows-side project;
- PHP Script debug: the breakpoint in `calc.php` line 4 stops in `add`, `$sum` = 5, the frame path is the
  Windows project file (mapped back from `/mnt/d/…`), Resume lets the script finish and print 5;
- PHPUnit debug: the breakpoint in `src/Calc.php` line 9 stops in `App\Calc->add`, `$sum` = 5, path mapped
  back; after Resume the test run passes;
- Xdebug's own log in the distribution, for both processes: `Connecting to configured address/port:
  172.19.96.1:50408` → `Connected to debugging client: 172.19.96.1:50408` — the launch-time resolver picked
  the NAT default gateway (the Windows host) and the IDE's port.

No product change was needed. Harness notes: the Windows checkout delivers the shell script with CRLF (the
workflow strips it); run 48974725396, which started the test with the runner's inherited stdin, hung in the
acceptance step without output and was cancelled — the passing recipe runs the test with stdin from `NUL`
and a 15-minute bound with a process snapshot on a hang (the cause of that hang was not isolated).

Not covered: mirrored networking and WSL 1 with a real session (resolver unit-tested only); a project whose
PHPUnit is `vendor/bin/phpunit` installed by Composer inside the distribution (Composer's bin entry on
`/mnt/<drive>` is a Linux symlink, which a Windows process may not see as a file — the test uses
`phpunit.phar`); the debugger tool window itself (the test drives the application object headlessly).

### Composer-installed `vendor/bin/phpunit` — 2026-12-12

Run 48983137477 (same workflow and runner image; both gated tests pass): second case
`wsl_interpreter_debugs_a_composer_installed_phpunit_from_the_windows_host`
(`RUSTPHP_WSL_COMPOSER_PHPUNIT=1`). `composer install` (Ubuntu 24.04's Composer 2, `phpunit/phpunit ^11`)
runs inside the distribution in a Windows-side project. On `/mnt/<drive>` Composer writes the bin entries
as proxy files, not symlinks (`vendor/bin/phpunit` 3689 bytes plus `phpunit.bat`), so Windows sees a
regular file (`is_file` true, not a symlink) and `runner_script` returns `vendor\bin\phpunit`; the PHPUnit
debug session then stops at `src/Calc.php` line 9 in `App\Calc->add` with the path mapped back, and the run
passes after Resume. The suspected gap (a Linux symlink the Windows-side lookup cannot see) does not occur
with Composer on a Windows-side project; no product change. Still not covered: a project inside the
distribution (`\\wsl.localhost\…`, where Composer does create symlinks) debugged with PHPUnit, mirrored
networking, WSL 1.
