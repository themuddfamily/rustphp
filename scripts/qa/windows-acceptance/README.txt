RustPHP Windows acceptance pack
===============================

Run once, from a normal (non-admin) PowerShell window:

  powershell -ExecutionPolicy Bypass -File .\Run-Acceptance.ps1

It takes 10-20 minutes and asks a few Y/N questions (answer S to skip any).
Results are written next to the script as results.md and results.json; the
sub-scripts also leave their own *-summary.txt / *-report.json files here.

Useful options (everything is optional; missing tools are reported as SKIP):
  -Php C:\php\php.exe        Windows PHP CLI (native PHP checks, preview in browser)
  -ZendPhp C:\zend\php.exe   PHP with the Zend Debugger extension
  -Distro Ubuntu             WSL distribution (default: WSL's default)
  -VagrantDir C:\vm\box      folder with the Vagrantfile of a running machine with php
  -Scheme C:\x\My.icls       exported reference-ide color schemes (reference-ide's own are found)
  -NoManual                  no questions
  -NoGui                     no RustPHP windows (WebView2 / MSIX GUI checks)
  -SkipInstallers            do not install the MSI / Inno / MSIX packages

Sections and roadmap items
  native icon, version, About dialog ............ Product identity (93)
  MSI + browsers + WebView2 preview ............. builds/packaging (808, 809), Web Browsers (682), PHP preview (683)
  Inno Setup install/uninstall .................. 808, 809 (needs Inno Setup 6)
  MSIX manifest + install ........................ 93, 808, 809 (install needs the Windows SDK)
  "Open with RustPHP" ............................ 809
  Native Windows PHP .............................. CLI Interpreters (488)
  reference-ide color schemes .......................... 127, 298, 303
  WSL php / node / npm / Xdebug from WSL ......... 487, 489, 577, 798
  Vagrant php ...................................... 487, 489
  Zend Debugger ..................................... 585
  NVDA, contrast theme, keyboard only ............ Accessibility (827)

Nothing is uploaded. Installers go into temporary per-user folders and are
removed again; existing RustPHP installations are left alone (those checks skip).
