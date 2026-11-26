# RustPHP Windows acceptance (all Windows-only roadmap checks in one run).
#
# Run from a normal (non-admin) PowerShell window:
#
#   powershell -ExecutionPolicy Bypass -File .\Run-Acceptance.ps1
#
# Options (all optional; anything missing is asked for once or skipped):
#   -Php C:\php\php.exe      a Windows PHP CLI (PHP backend checks, built-in server preview)
#   -ZendPhp C:\zend\php.exe a PHP with the Zend Debugger extension loaded
#   -Distro Ubuntu           WSL distribution for the WSL checks (default: WSL's default)
#   -VagrantDir C:\vm\box    folder holding a Vagrantfile of a running machine with php
#   -Scheme a.icls,b.jar     reference-ide color schemes to import (reference-ide's own
#                            %APPDATA%\rustphp\rustphp*\colors\*.icls are found automatically)
#   -NoManual                skip every question that needs you to look at something
#   -NoGui                   do not open RustPHP windows (WebView2 preview, MSIX GUI)
#   -SkipInstallers          do not install/uninstall the MSI, Inno or MSIX packages
#
# The script runs the pack's checks, asks a few Y/N questions for things only a
# person can judge (artwork, screen reader speech), and writes results.json and
# results.md next to itself. Installers are installed per user into temporary
# folders and removed again; your file associations are compared before/after
# by the sub-scripts. Nothing is uploaded anywhere.
param(
    [string]$Php = '',
    [string]$ZendPhp = '',
    [string]$Distro = '',
    [string]$VagrantDir = '',
    [string[]]$Scheme = @(),
    [switch]$NoManual,
    [switch]$NoGui,
    [switch]$SkipInstallers
)

$ErrorActionPreference = 'Continue'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$results = New-Object System.Collections.Generic.List[object]
$work = Join-Path ([IO.Path]::GetTempPath()) ('rustphp-acceptance-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
New-Item -ItemType Directory -Force $work | Out-Null
$helper = Join-Path $here 'windows_platform_acceptance.exe'
$app = Join-Path $here 'rustphp.exe'

function Add-Result([string]$id, [string]$items, [string]$status, [string]$detail) {
    $results.Add([pscustomobject][ordered]@{ id = $id; roadmap = $items; status = $status; detail = $detail })
    $color = switch ($status) { 'pass' { 'Green' } 'fail' { 'Red' } default { 'Yellow' } }
    Write-Host ("{0,-5} {1}: {2}" -f $status.ToUpper(), $id, $detail) -ForegroundColor $color
}
function Ask([string]$id, [string]$items, [string]$question) {
    if ($NoManual) { Add-Result $id $items 'skip' 'manual check skipped (-NoManual)'; return }
    Write-Host ''
    Write-Host "[$id] $question" -ForegroundColor Cyan
    do { $answer = (Read-Host '  Y = yes, N = no, S = skip').Trim().ToUpper() } while ($answer -notin @('Y', 'N', 'S'))
    $note = ''
    if ($answer -ne 'Y') { $note = Read-Host '  Optional note (Enter for none)' }
    $status = switch ($answer) { 'Y' { 'pass' } 'N' { 'fail' } default { 'skip' } }
    Add-Result $id $items $status (($question + $(if ($note) { " -- note: $note" } else { '' })))
}
function Run-Exe([string]$exe, [string[]]$arguments, [int]$timeoutSeconds = 300) {
    $start = New-Object Diagnostics.ProcessStartInfo
    $start.FileName = $exe
    $start.Arguments = (($arguments | ForEach-Object {
        if ($_ -and $_ -notmatch '[\s"]') { $_ } else { '"' + ($_ -replace '(\\*)"', '$1$1\"' -replace '(\\+)$', '$1$1') + '"' }
    }) -join ' ')
    $start.WorkingDirectory = $work
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $p = [Diagnostics.Process]::Start($start)
    $out = $p.StandardOutput.ReadToEndAsync(); $err = $p.StandardError.ReadToEndAsync()
    if (-not $p.WaitForExit($timeoutSeconds * 1000)) { try { $p.Kill() } catch {}; return [pscustomobject]@{ Code = -1; Out = $out.Result; Err = "timed out after $timeoutSeconds s" } }
    $p.WaitForExit()
    return [pscustomobject]@{ Code = $p.ExitCode; Out = $out.Result; Err = $err.Result }
}
function Run-Helper([string[]]$arguments, [int]$timeoutSeconds = 180) {
    $r = Run-Exe $helper $arguments $timeoutSeconds
    try { return ($r.Out | ConvertFrom-Json) } catch { return [pscustomobject]@{ error = "helper exit $($r.Code): $($r.Out) $($r.Err)".Trim() } }
}
function Run-SubScript([string]$id, [string]$items, [string]$script, [string[]]$arguments, [string]$summaryName) {
    $path = Join-Path $here $script
    if (-not (Test-Path $path)) { Add-Result $id $items 'skip' "$script is not in the pack"; return }
    Write-Host ''
    Write-Host "== $script $($arguments -join ' ')" -ForegroundColor Cyan
    & powershell -NoProfile -ExecutionPolicy Bypass -File $path @arguments | Out-Host
    $summary = Join-Path $here $summaryName
    if (-not (Test-Path $summary)) { Add-Result $id $items 'fail' "$script wrote no $summaryName (exit $LASTEXITCODE)"; return }
    $lines = Get-Content $summary
    $pass = @($lines | Where-Object { $_ -match '^PASS' }).Count
    $fail = @($lines | Where-Object { $_ -match '^FAIL' })
    $skip = @($lines | Where-Object { $_ -match '^SKIP' }).Count
    $status = if ($fail.Count) { 'fail' } elseif ($pass) { 'pass' } else { 'skip' }
    $detail = "$pass passed, $($fail.Count) failed, $skip skipped (see $summaryName)"
    if ($fail.Count) { $detail += ': ' + (($fail | Select-Object -First 5) -join ' | ') }
    Add-Result $id $items $status $detail
}
function Find-Tool([string]$name, [string[]]$globs) {
    $cmd = Get-Command $name -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($cmd) { return $cmd.Source }
    foreach ($g in $globs) {
        $hit = Get-ChildItem -Path $g -ErrorAction SilentlyContinue | Sort-Object FullName -Descending | Select-Object -First 1
        if ($hit) { return $hit.FullName }
    }
    return $null
}

Write-Host "RustPHP Windows acceptance  $(Get-Date -Format s)  ($([Environment]::OSVersion.VersionString))"
$packInfo = Join-Path $here 'pack-info.txt'
if (Test-Path $packInfo) { Get-Content $packInfo | ForEach-Object { Write-Host "pack: $_" } }

# --- 0. Pack integrity ----------------------------------------------------------
$sums = Join-Path $here 'SHA256SUMS'
if (Test-Path $sums) {
    $bad = @()
    foreach ($line in Get-Content $sums) {
        if ($line -notmatch '^([0-9a-f]{64})\s+\*?(.+)$') { continue }
        $file = Join-Path $here $Matches[2]
        if (-not (Test-Path -LiteralPath $file)) { $bad += "$($Matches[2]) missing"; continue }
        if ((Get-FileHash -Algorithm SHA256 -LiteralPath $file).Hash.ToLower() -ne $Matches[1]) { $bad += "$($Matches[2]) changed" }
    }
    if ($bad.Count) { Add-Result 'pack-hashes' '-' 'fail' ($bad -join ', ') } else { Add-Result 'pack-hashes' '-' 'pass' 'every file matches SHA256SUMS' }
} else { Add-Result 'pack-hashes' '-' 'skip' 'no SHA256SUMS' }

# --- 1. Product identity and portable build -------------------------------------
$iconOut = & powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $here 'check-native-icon.ps1') 2>&1 | Out-String
Add-Result 'native-icon' '93' $(if ($LASTEXITCODE -eq 0) { 'pass' } else { 'fail' }) ("rustphp.exe icon resources: " + ($iconOut.Trim() -replace '\s*\r?\n\s*', ' | '))
Ask 'icon-artwork' '93' "In Explorer, view this folder with Large icons and then Details. Does rustphp.exe show the RustPHP logo at both sizes?"
$v = Run-Exe $app @('--verbose', '--version') 60
$versionText = ($v.Out + $v.Err).Trim()
Add-Result 'portable-version' '93, 808' $(if ($v.Code -eq 0 -and $versionText -match 'RustPHP') { 'pass' } else { 'fail' }) ("rustphp --verbose --version (exit $($v.Code)): " + ($versionText -replace '\s*\r?\n\s*', ' | '))
Ask 'about-dialog' '93' "Start rustphp.exe from this folder. Do the splash screen, the window/taskbar icon and Help > About all show the RustPHP name and logo (no RustPy/PyCharm leftovers)?"

# --- 2. Installers: MSI (+ browsers/WebView2 preview), Inno Setup, MSIX ---------
$pack2 = @()
if (-not $NoGui) { $pack2 += '-Gui' }
if ($SkipInstallers) { $pack2 += '-SkipMsiInstall' }
Run-SubScript 'msi-and-browsers' '808, 809, 682, 683' 'run-windows-acceptance-2.ps1' $pack2 'windows-acceptance-2-summary.txt'

$iscc = Find-Tool 'ISCC.exe' @("${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe", "$env:ProgramFiles\Inno Setup 6\ISCC.exe", "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe")
$iss = Join-Path $here 'installer-src\packaging\windows\rustphp.iss'
if (-not $iscc) {
    Add-Result 'inno-setup' '808, 809' 'skip' 'Inno Setup 6 is not installed (winget install JRSoftware.InnoSetup)'
} else {
    $innoOut = Join-Path $work 'inno'
    $c = Run-Exe $iscc @("/DBinDir=$here", "/DOutDir=$innoOut", '/DArch=x86_64', $iss) 600
    $setup = Get-ChildItem $innoOut -Filter '*-setup.exe' -ErrorAction SilentlyContinue | Select-Object -First 1
    if (-not $setup) {
        Add-Result 'inno-setup' '808, 809' 'fail' "ISCC failed (exit $($c.Code)): $(($c.Out + $c.Err) -split "`n" | Select-Object -Last 4)"
    } elseif ($SkipInstallers) {
        Add-Result 'inno-setup' '808, 809' 'pass' "compiled $($setup.Name); install skipped (-SkipInstallers)"
    } else {
        $dir = Join-Path $work 'inno-install'
        $uninstallKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{51BF4178-916E-4112-97A6-4F82CB481F92}_is1'
        $existing = Test-Path $uninstallKey
        if ($existing) {
            Add-Result 'inno-setup' '808, 809' 'skip' "compiled $($setup.Name); RustPHP is already installed with Inno Setup, not touching it"
        } else {
            $i = Run-Exe $setup.FullName @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/CURRENTUSER', "/DIR=$dir", '/TASKS=', '/NOICONS') 600
            $installed = (Test-Path (Join-Path $dir 'rustphp.exe')) -and (Test-Path $uninstallKey)
            $name = if ($installed) { (Get-ItemProperty $uninstallKey).DisplayName } else { '' }
            $unins = Get-ChildItem $dir -Filter 'unins*.exe' -ErrorAction SilentlyContinue | Select-Object -First 1
            if ($unins) { Run-Exe $unins.FullName @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART') 600 | Out-Null; Start-Sleep 3 }
            $removed = -not (Test-Path $uninstallKey) -and -not (Test-Path (Join-Path $dir 'rustphp.exe'))
            $ok = $i.Code -eq 0 -and $installed -and $name -match 'RustPHP' -and $removed
            Add-Result 'inno-setup' '808, 809' $(if ($ok) { 'pass' } else { 'fail' }) "setup exit $($i.Code); installed=$installed as '$name' (AppId 51BF4178…); uninstalled cleanly=$removed"
        }
    }
}

$makeappx = Find-Tool 'makeappx.exe' @("${env:ProgramFiles(x86)}\Windows Kits\10\bin\10.*\x64\makeappx.exe")
$signtool = Find-Tool 'signtool.exe' @("${env:ProgramFiles(x86)}\Windows Kits\10\bin\10.*\x64\signtool.exe")
$stage = Join-Path $here 'msix-stage'
$manifest = Join-Path $stage 'AppxManifest.xml'
if (Test-Path $manifest) {
    [xml]$m = Get-Content $manifest
    $ident = $m.Package.Identity
    $exts = @($m.SelectNodes("//*[local-name()='FileType']") | ForEach-Object { $_.InnerText })
    $idName = $ident.GetAttribute('Name'); $idPublisher = $ident.GetAttribute('Publisher'); $idVersion = $ident.GetAttribute('Version')
    $ok = $idName -and $idPublisher -and ($exts -contains '.php') -and ($exts -contains '.twig') -and -not ($exts -contains '.py')
    Add-Result 'msix-manifest' '93, 809' $(if ($ok) { 'pass' } else { 'fail' }) "Identity $idName / $idPublisher v$idVersion (placeholders until Partner Center); file types: $($exts -join ' ')"
}
if (-not ($makeappx -and $signtool)) {
    Add-Result 'msix-install' '808, 809' 'skip' 'Windows SDK makeappx/signtool not found (winget install Microsoft.WindowsSDK.10.0.26100), so the MSIX could not be packed here'
} elseif ($SkipInstallers) {
    Add-Result 'msix-install' '808, 809' 'skip' 'installers skipped (-SkipInstallers)'
} else {
    $msix = Join-Path $here ('rustphp-windows-x64-test-signed.msix')
    Remove-Item $msix -ErrorAction SilentlyContinue
    $p = Run-Exe $makeappx @('pack', '/o', '/d', $stage, '/p', $msix) 600
    $s = Run-Exe $signtool @('sign', '/fd', 'SHA256', '/f', (Join-Path $here 'rustphp-msix-test.pfx'), '/p', 'rustphp-test', $msix) 300
    if ($p.Code -ne 0 -or $s.Code -ne 0) {
        Add-Result 'msix-install' '808, 809' 'fail' "makeappx exit $($p.Code), signtool exit $($s.Code): $((($p.Out + $p.Err + $s.Out + $s.Err) -split "`n" | Select-Object -Last 4) -join ' | ')"
    } else {
        $msixArgs = @('-Package', $msix)
        if (-not $NoGui) { $msixArgs += '-Gui' }
        Run-SubScript 'msix-install' '808, 809' 'run-msix-acceptance.ps1' $msixArgs 'msix-acceptance-summary.txt'
    }
}
Ask 'open-with' '809' "If RustPHP is installed with associations (or after the MSI full install above): right-click a .php file > Open with. Is RustPHP offered with its icon, and does it open the file?"

# --- 3. Native PHP on Windows ----------------------------------------------------
if (-not $Php) { $cmd = Get-Command php.exe -ErrorAction SilentlyContinue | Select-Object -First 1; if ($cmd) { $Php = $cmd.Source } }
if ($Php -and (Test-Path $Php)) {
    Run-SubScript 'windows-php' '488' 'run-php-acceptance.ps1' @('-Php', $Php) 'php-acceptance-summary.txt'
} else { Add-Result 'windows-php' '488' 'skip' 'no Windows php.exe on PATH (pass -Php C:\php\php.exe)' }

# --- 4. reference-ide color schemes ----------------------------------------------------
$schemes = @($Scheme | Where-Object { $_ })
# Exported schemes of installed IntelliJ-platform IDEs: %APPDATA%\<vendor>\<IDE><version>\colors\*.icls.
$schemes += @(Get-ChildItem "$env:APPDATA\*\*\colors\*.icls" -ErrorAction SilentlyContinue | ForEach-Object { $_.FullName })
if (-not $schemes.Count -and -not $NoManual) {
    Write-Host ''
    Write-Host 'No reference-ide color schemes found. In reference-ide: Settings > Editor > Color Scheme > gear > Export > IntelliJ IDEA color scheme (.icls).' -ForegroundColor Cyan
    $typed = (Read-Host '  Path of an exported .icls/.jar (Enter to skip)').Trim().Trim('"')
    if ($typed) { $schemes += $typed }
}
if (-not $schemes.Count) {
    Add-Result 'rustphp-schemes' '127, 298, 303' 'skip' 'no exported reference-ide scheme available'
} else {
    $r = Run-Helper (@('scheme') + $schemes)
    foreach ($s in @($r.schemes)) {
        if ($s.error) { Add-Result "scheme $(Split-Path -Leaf $s.path)" '127, 298, 303' 'fail' $s.error; continue }
        $rep = $s.report
        $ok = $rep.php_round_trip -and ($rep.php_keys.Count -gt 0 -or $rep.attribute_keys -eq 0)
        $ignored = @($rep.ignored_keys | Where-Object { $_ -match '^(PHP|PHPDOC|BLADE|TWIG|SMARTY|LATTE)' })
        Add-Result "scheme $(Split-Path -Leaf $s.path)" '127, 298, 303' $(if ($ok -and -not $ignored.Count) { 'pass' } else { 'fail' }) ("'$($rep.name)' (parent $($rep.parent)): $($rep.attribute_keys) keys, $($rep.php_keys.Count) PHP/Blade/Twig applied, $($rep.general_keys) general, $($rep.ignored_keys.Count) ignored" + $(if ($ignored.Count) { "; PHP-family keys not recognised: $($ignored -join ', ')" } else { '' }) + "; $(@($rep.default_keys).Count) language-default DEFAULT_* keys applied; round trip $($rep.php_round_trip)")
    }
    Ask 'scheme-visual' '127, 298, 303' "Start RustPHP, Settings > Editor > Color Scheme > PHP > 'Effects, inheritance and scheme files', import $(Split-Path -Leaf $schemes[0]) and Apply. Does the PHP demo text (and PHPDoc/Blade/Twig pages) look like the same scheme in rustphp?"
}

# --- 5. WSL: PHP interpreter, Node, Xdebug from WSL ------------------------------
$wsl = Get-Command wsl.exe -ErrorAction SilentlyContinue
if (-not $wsl) {
    Add-Result 'wsl-php' '489, 487' 'skip' 'WSL is not installed'
} else {
    $wslArgs = @('wsl', '--work', $work)
    if ($Distro) { $wslArgs += @('--distro', $Distro) }
    $r = Run-Helper $wslArgs 300
    if ($r.error) { Add-Result 'wsl-php' '489, 487' 'fail' $r.error }
    else {
        $dists = if ($r.distributions -is [array]) { $r.distributions -join ', ' } else { "$($r.distributions.error)" }
        $phpOk = -not $r.php.error
        $detail = "distributions: $dists; work maps to $($r.work_mapped); php: " + $(if ($phpOk) { "$($r.php.version) ($($r.php.debugger))" } else { $r.php.error })
        Add-Result 'wsl-php' '489, 487' $(if ($phpOk -and $r.work_mapped -like '/mnt/*') { 'pass' } elseif (-not $phpOk -and "$($r.php.error)" -match 'not found|No such file') { 'skip' } else { 'fail' }) $detail
        foreach ($tool in 'node', 'npm') {
            $t = $r.node.$tool
            if ($t.version) { Add-Result "wsl-$tool" '798' 'pass' "$tool $($t.version) through the WSL target" }
            elseif ("$($t.error)" -match 'not found|127') { Add-Result "wsl-$tool" '798' 'skip' "$tool is not installed in WSL: $($t.error)" }
            else { Add-Result "wsl-$tool" '798' 'fail' "$($t.error)" }
        }
        if ($phpOk -and $r.php.xdebug) {
            $dbgArgs = @('wsl-debug', '--work', $work)
            if ($Distro) { $dbgArgs += @('--distro', $Distro) }
            $d = Run-Helper $dbgArgs 120
            $netMode = ''
            try { $netMode = ((& wsl.exe @($(if ($Distro) { @('-d', $Distro) } else { @() })) wslinfo --networking-mode) 2>$null | Out-String).Trim() } catch {}
            if ($d.maps_to_script) { Add-Result 'wsl-xdebug' '577, 489' 'pass' "$($d.engine) connected to $($d.client_host):$($d.port); $($d.fileuri) maps back to the Windows script (WSL networking: $netMode)" }
            else { Add-Result 'wsl-xdebug' '577, 489' 'fail' "client host $($d.client_host):$($d.port), WSL networking '$netMode': $($d.error) fileuri=$($d.fileuri) mapped=$($d.mapped_back) stderr=$($d.stderr)" }
        } elseif ($phpOk) { Add-Result 'wsl-xdebug' '577' 'skip' 'php in WSL has no Xdebug (sudo apt install php-xdebug)' }
    }
}

# --- 6. Vagrant ------------------------------------------------------------------
$vagrant = Get-Command vagrant.exe -ErrorAction SilentlyContinue
if (-not $vagrant) { Add-Result 'vagrant-php' '489, 487' 'skip' 'Vagrant is not installed' }
else {
    if (-not $VagrantDir -and -not $NoManual) { $VagrantDir = (Read-Host 'Folder with the Vagrantfile of a running machine that has php (Enter to skip)').Trim().Trim('"') }
    if (-not $VagrantDir) { Add-Result 'vagrant-php' '489, 487' 'skip' 'no Vagrant machine given' }
    else {
        $r = Run-Helper @('vagrant', '--work', $work, '--vagrantfile-dir', $VagrantDir) 600
        if ($r.error -or $r.php.error) { Add-Result 'vagrant-php' '489, 487' 'fail' "$($r.error)$($r.php.error)" }
        else { Add-Result 'vagrant-php' '489, 487' 'pass' "php $($r.php.version) in the Vagrant machine; $VagrantDir maps to $($r.mapped)" }
    }
}

# --- 7. Zend Debugger --------------------------------------------------------------
if (-not $ZendPhp) { Add-Result 'zend-debugger' '585' 'skip' 'no PHP with the Zend Debugger given (-ZendPhp)' }
else {
    $r = Run-Helper @('zend', '--work', $work, '--php', $ZendPhp) 120
    if ($r.skipped) { Add-Result 'zend-debugger' '585' 'skip' $r.skipped }
    elseif ($r.handshake) { Add-Result 'zend-debugger' '585' 'pass' "Zend Debugger session started for $($r.script) (query $($r.query))" }
    else { Add-Result 'zend-debugger' '585' 'fail' "$($r.error)" }
}

# --- 8. PHP preview in the browser -------------------------------------------------
if ($Php -and (Test-Path $Php)) {
    Ask 'php-preview' '683, 682' "Open the folder '$here\sample-project' in RustPHP (interpreter: $Php), open index.php and use Open in Browser > Built-in Preview, then Edge. Does each show 'Hello from PHP <version>' (served by PHP, not file://), and does saving a change reload it?"
} else { Add-Result 'php-preview' '683' 'skip' 'needs a Windows php.exe (-Php)' }

# --- 9. Accessibility ------------------------------------------------------------------
$nvda = Find-Tool 'nvda.exe' @("${env:ProgramFiles(x86)}\NVDA\nvda.exe", "$env:ProgramFiles\NVDA\nvda.exe")
if ($nvda) {
    Ask 'nvda' '827' "Start NVDA, then RustPHP. Tab through the Welcome screen and the Settings dialog: does NVDA speak each button, field and tree item with a sensible name and role?"
} else { Add-Result 'nvda' '827' 'skip' 'NVDA is not installed (winget install NVAccess.NVDA)' }
Ask 'high-contrast' '827' "Turn on a Windows contrast theme (Left Alt + Left Shift + Print Screen), start RustPHP: do the editor, tool windows and dialogs follow it with readable text? (Turn it off again afterwards.)"
Ask 'keyboard-only' '827' "Without the mouse: open a project, a file, Settings and the Run tool window, and close them again. Is every step reachable with the keyboard with a visible focus ring?"

# --- results ---------------------------------------------------------------------------
$counts = $results | Group-Object status | ForEach-Object { "$($_.Count) $($_.Name)" }
$doc = [ordered]@{
    pack = $(if (Test-Path $packInfo) { (Get-Content $packInfo) -join '; ' } else { '' })
    windows = [Environment]::OSVersion.VersionString
    finished = (Get-Date -Format s)
    totals = ($counts -join ', ')
    results = $results
}
$doc | ConvertTo-Json -Depth 6 | Set-Content -Encoding utf8 (Join-Path $here 'results.json')
$md = New-Object System.Collections.Generic.List[string]
$md.Add('# RustPHP Windows acceptance results'); $md.Add('')
$md.Add("Pack: $($doc.pack)  "); $md.Add("Windows: $($doc.windows)  "); $md.Add("Finished: $($doc.finished)  "); $md.Add("Totals: $($doc.totals)"); $md.Add('')
$md.Add('| Check | Roadmap | Status | Detail |'); $md.Add('| --- | --- | --- | --- |')
foreach ($r in $results) { $md.Add("| $($r.id) | $($r.roadmap) | $($r.status.ToUpper()) | $(($r.detail -replace '\|', '/') -replace '\r?\n', ' ') |") }
$md | Set-Content -Encoding utf8 (Join-Path $here 'results.md')
Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
Write-Host ''
Write-Host "Totals: $($doc.totals). Results: $here\results.md and results.json" -ForegroundColor Cyan
