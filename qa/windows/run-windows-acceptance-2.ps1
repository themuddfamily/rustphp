# RustPy Windows acceptance, pack 2: the Add Interpreter dialog's environment
# flows, Web Browsers and Preview (detection, Open in browser, Open URL,
# WebView2 built-in preview) and the MSI package.
#
# Run from a normal (non-admin) PowerShell window in the folder holding this
# script and the files of the pack:
#
#   powershell -ExecutionPolicy Bypass -File .\run-windows-acceptance-2.ps1
#
# Options:
#   -Python C:\Python314\python.exe   base interpreter for new environments
#                                     (default: C:\Python314\python.exe when it
#                                     exists, else the py launcher's default)
#   -Distro Ubuntu      also add that WSL distribution's python3 as an interpreter
#   -Gui                also open the real RustPy window (about 20 s, closes
#                       itself) to check the WebView2 built-in preview
#   -SkipMsiInstall     build and validate the MSI but do not install it
#   -KeepTemp           keep the temporary folder for inspection
#
# Everything happens in one folder under %TEMP% that is deleted at the end.
# Browsers run headless with throw-away profiles. The MSI is installed per
# user into that temporary folder and uninstalled again, only when no RustPy
# installation or per-user .py/.pyi/.ipynb association exists (otherwise the
# install step is skipped and the exact manual command is printed); any
# registry or PATH difference left by the uninstall is reported and restored.
# Results: windows-acceptance-2-summary.txt and windows-acceptance-2-report.json
# next to this script; send the summary (or both files) back.

param(
    [string]$Python = '',
    [string]$Distro = '',
    [switch]$Gui,
    [switch]$SkipMsiInstall,
    [switch]$KeepTemp
)

$ErrorActionPreference = 'Continue'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$summary = New-Object System.Collections.Generic.List[string]
$fails = 0
$skips = 0
$fullReport = [ordered]@{}

function Note($line) { $summary.Add($line); Write-Host $line }
function Check($ok, $what) {
    if ($ok) { Note "PASS  $what" } else { Note "FAIL  $what"; $script:fails++ }
}
function Skip($what) { Note "SKIP  $what"; $script:skips++ }
function Norm($p) {
    if (-not $p) { return $null }
    $p = "$p".Trim().Trim('"')
    if ($p.StartsWith('\\?\')) { $p = $p.Substring(4) }
    try { $p = [System.IO.Path]::GetFullPath($p) } catch {}
    return $p.TrimEnd('\', '/').ToLowerInvariant()
}
function Same($a, $b) { return ((Norm $a) -and ((Norm $a) -eq (Norm $b))) }
function Under($child, $parent) {
    $c = Norm $child; $p = Norm $parent
    $sep = [string][System.IO.Path]::DirectorySeparatorChar
    return ($c -and $p -and ($c -eq $p -or $c.StartsWith($p + $sep)))
}

# Console-mode guard (wsl.exe and some tools leave the console without
# newline auto-return; see run-windows-acceptance.ps1).
try {
    Add-Type -Namespace RustPyQa2 -Name ConsoleMode -MemberDefinition @'
[System.Runtime.InteropServices.DllImport("kernel32.dll")] public static extern System.IntPtr GetStdHandle(int n);
[System.Runtime.InteropServices.DllImport("kernel32.dll")] public static extern bool GetConsoleMode(System.IntPtr h, out uint mode);
[System.Runtime.InteropServices.DllImport("kernel32.dll")] public static extern bool SetConsoleMode(System.IntPtr h, uint mode);
'@ -ErrorAction Stop
    $consoleModeApi = $true
} catch { $consoleModeApi = $false }
function Save-ConsoleMode {
    if (-not $consoleModeApi) { return $null }
    $modes = @{}
    try {
        foreach ($n in -10, -11, -12) {
            $m = [uint32]0
            if ([RustPyQa2.ConsoleMode]::GetConsoleMode([RustPyQa2.ConsoleMode]::GetStdHandle($n), [ref]$m)) { $modes[$n] = $m }
        }
    } catch {}
    return $modes
}
function Restore-ConsoleMode($modes) {
    if (-not $modes) { return }
    try { foreach ($n in $modes.Keys) { [void][RustPyQa2.ConsoleMode]::SetConsoleMode([RustPyQa2.ConsoleMode]::GetStdHandle($n), $modes[$n]) } } catch {}
}
function Quote-Arg([string]$a) {
    if ($a -and $a -notmatch '[\s"]') { return $a }
    return '"' + ($a -replace '(\\*)"', '$1$1\"' -replace '(\\+)$', '$1$1') + '"'
}
# Runs a tool with redirected streams and no console of its own; returns
# @{ Code; Out (string[]); Err (string[]) }.
# Ground-truth Python calls print UTF-8 (paths contain a non-ASCII letter);
# the RustPy helpers run with the environment unchanged (-AsIs).
function Invoke-Tool([string]$file, [string[]]$arguments, [int]$timeoutMs = 120000, [switch]$AsIs) {
    $saved = Save-ConsoleMode
    try {
        $info = New-Object System.Diagnostics.ProcessStartInfo
        if (-not $AsIs) { $info.EnvironmentVariables['PYTHONIOENCODING'] = 'utf-8' }
        $info.FileName = $file
        $info.Arguments = (($arguments | ForEach-Object { Quote-Arg $_ }) -join ' ')
        $info.UseShellExecute = $false
        $info.CreateNoWindow = $true
        $info.RedirectStandardInput = $true
        $info.RedirectStandardOutput = $true
        $info.RedirectStandardError = $true
        $p = [System.Diagnostics.Process]::Start($info)
        $p.StandardInput.Close()
        $out = New-Object System.IO.MemoryStream
        $err = New-Object System.IO.MemoryStream
        $t1 = $p.StandardOutput.BaseStream.CopyToAsync($out)
        $t2 = $p.StandardError.BaseStream.CopyToAsync($err)
        if (-not $p.WaitForExit($timeoutMs)) {
            try { $p.Kill() } catch {}
            return @{ Code = -1; Out = @(); Err = @("timed out after $timeoutMs ms") }
        }
        [void]$t1.Wait(5000); [void]$t2.Wait(5000)
        $decode = {
            param($bytes)
            if ($bytes.Length -ge 2 -and $bytes[1] -eq 0) { [System.Text.Encoding]::Unicode.GetString($bytes) }
            else { [System.Text.Encoding]::UTF8.GetString($bytes) }
        }
        $split = { param($t) @($t -split "`r?`n" | ForEach-Object { $_.Trim([char]0, [char]0xFEFF, ' ') } | Where-Object { $_ }) }
        return @{ Code = $p.ExitCode; Out = (& $split (& $decode $out.ToArray())); Err = (& $split (& $decode $err.ToArray())) }
    } catch {
        return @{ Code = -1; Out = @(); Err = @("could not run ${file}: $_") }
    } finally {
        Restore-ConsoleMode $saved
    }
}
# Runs a pack helper that prints one JSON document; returns the parsed object.
function Invoke-Helper([string]$name, [string[]]$arguments, [int]$timeoutMs) {
    $exe = Join-Path $here $name
    if (-not (Test-Path $exe)) { Note "FAIL  $name not found next to this script"; $script:fails++; return $null }
    $r = Invoke-Tool $exe $arguments $timeoutMs -AsIs
    $r.Err | Out-File -Encoding utf8 (Join-Path $here ("windows-acceptance-2-" + [IO.Path]::GetFileNameWithoutExtension($name) + "-stderr.txt"))
    try { return (($r.Out -join "`n") | ConvertFrom-Json) } catch {
        Note "FAIL  $name did not print a report (exit $($r.Code)): $(($r.Err | Select-Object -Last 5) -join ' | ')"
        $script:fails++
        return $null
    }
}
function Python-Version([string]$python) {
    $r = Invoke-Tool $python @('-c', "import sys;print('%d.%d.%d' % sys.version_info[:3])") 60000
    return "$($r.Out | Select-Object -First 1)".Trim()
}
function Step($report, [string]$name) { return @($report.steps | Where-Object { $_.name -eq $name }) | Select-Object -First 1 }
function Read-Cfg([string]$dir) {
    $cfg = @{}
    $file = Join-Path $dir 'pyvenv.cfg'
    if (Test-Path -LiteralPath $file) {
        foreach ($l in Get-Content -LiteralPath $file) {
            if ($l -match '^\s*([^=]+?)\s*=\s*(.*)$') { $cfg[$Matches[1].ToLowerInvariant()] = $Matches[2].Trim() }
        }
    }
    return $cfg
}
function Processes-Matching([string]$text) {
    $t = $text.ToLowerInvariant()
    return @(Get-CimInstance Win32_Process -ErrorAction SilentlyContinue | Where-Object { $_.CommandLine -and $_.CommandLine.ToLowerInvariant().Contains($t) })
}

$stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
# %LOCALAPPDATA%\Temp rather than %TEMP%, which can be an 8.3 short path.
$tempRoot = Join-Path $env:LOCALAPPDATA 'Temp'
if (-not (Test-Path -LiteralPath $tempRoot)) { $tempRoot = [System.IO.Path]::GetTempPath() }
$tmp = Join-Path $tempRoot "rustpy-acceptance-2-$stamp-$PID"
New-Item -ItemType Directory -Force $tmp | Out-Null

Note "RustPy Windows acceptance 2  $(Get-Date -Format s)"
Note "Windows $([System.Environment]::OSVersion.VersionString)"
$packInfo = Join-Path $here 'pack-info.txt'
if (Test-Path $packInfo) { foreach ($l in Get-Content $packInfo) { Note "pack: $l" } }
Note "temporary folder: $tmp"
Note ""

# The user's own RustPy catalogue must not change (the helpers use the temp folder).
$userCatalogue = Join-Path $env:APPDATA 'rustpy\interpreter-registry.json'
$catalogueBefore = if (Test-Path -LiteralPath $userCatalogue) { (Get-Item -LiteralPath $userCatalogue).LastWriteTimeUtc.Ticks } else { 0 }

$msiInstalled = $false
$msiPath = $null
try {
# ============================================================================
Note "== 1. Add Interpreter: environments (Virtualenv / existing / system / py launcher / uv / WSL) =="
if (-not $Python) {
    if (Test-Path 'C:\Python314\python.exe') { $Python = 'C:\Python314\python.exe' }
    else {
        $pyl = Get-Command py.exe -ErrorAction SilentlyContinue
        if ($pyl) { $Python = "$((Invoke-Tool $pyl.Source @('-c', 'import sys;print(sys.executable)')).Out | Select-Object -First 1)".Trim() }
    }
}
if (-not $Python -or -not (Test-Path -LiteralPath $Python)) {
    Note "FAIL  no base Python found (pass -Python C:\path\python.exe)"; $fails++
} else {
    $baseVersion = Python-Version $Python
    Note "base interpreter: $Python ($baseVersion)"
    $helperArgs = @('--work', (Join-Path $tmp 'interp'), '--base', $Python)
    if ($Distro) { $helperArgs += @('--distro', $Distro) }
    Note "Creating environments through RustPy's environment manager (a minute or two)..."
    $ir = Invoke-Helper 'windows_interpreter_acceptance.exe' $helperArgs 1800000
    $fullReport['interpreters'] = $ir
    if ($ir) {
        $project = $ir.project
        $venv = Join-Path $project '.venv'
        $venvPy = Join-Path $venv 'Scripts\python.exe'

        $s = Step $ir 'new_virtualenv'
        Check ($s.ok) "Virtualenv > New with requirements.txt created and probed ($($s.ms) ms) $($s.error)"
        Check (Test-Path -LiteralPath $venvPy) "Scripts\python.exe exists in the new environment ($venvPy)"
        Check (Same $s.interpreter.path $venvPy) "selected interpreter is Scripts\python.exe: $($s.interpreter.path)"
        Check ($s.interpreter.is_venv -and $s.prefix_matches_location) "probe reports a virtual environment rooted at the chosen location (prefix $($s.interpreter.prefix))"
        Check ($s.interpreter.version -eq $baseVersion) "environment version $($s.interpreter.version) matches the base interpreter ($baseVersion)"
        $cfg = Read-Cfg $venv
        Check ((Same $cfg['home'] (Split-Path -Parent $Python)) -and $cfg['include-system-site-packages'] -eq 'false') "pyvenv.cfg: home = $($cfg['home']), include-system-site-packages = $($cfg['include-system-site-packages'])"
        if (Test-Path -LiteralPath $venvPy) {
            $imp = Invoke-Tool $venvPy @('-c', 'import rustpy_win_probe as m;print(m.VALUE);print(m.__file__)') 60000
            Check (($imp.Out | Select-Object -First 1) -eq '42' -and (Under ($imp.Out | Select-Object -Last 1) $venv)) "offline wheel from requirements.txt installed into the environment: $($imp.Out -join ' ') $($imp.Err -join ' ')"
            $show = Invoke-Tool $venvPy @('-m', 'pip', 'show', 'rustpy-win-probe') 120000
            Check (($show.Out -contains 'Version: 1.0')) "pip show rustpy-win-probe reports Version: 1.0"
            $pv = Invoke-Tool $venvPy @('-m', 'pip', '--version') 120000
            $pvLine = "$($pv.Out | Select-Object -First 1)"
            Check ($pv.Code -eq 0 -and $pvLine -match '^pip \d' -and ($pvLine.ToLowerInvariant().Contains((Norm $venv)))) "pip --version runs from the environment: $pvLine"
            Check ("$($s.pip_version.stdout)".Trim() -eq $pvLine.Trim()) "RustPy saw the same pip: $($s.pip_version.stdout)"
        }

        $s = Step $ir 'existing_virtualenv'
        Check ($s.ok -and $s.same_as_created) "Virtualenv > Existing selects the same interpreter ($($s.ms) ms) $($s.error)"

        foreach ($sys in @($ir.system_interpreters)) {
            $p = $sys.name.Substring(7)
            $truth = Python-Version $p
            Check ($sys.ok -and $sys.interpreter.version -eq $truth) "System interpreter / Reload paths: $p -> RustPy $($sys.interpreter.version) vs Windows $truth $($sys.error)"
        }
        if (-not @($ir.system_interpreters).Count) { Note "FAIL  no system interpreter discovered"; $fails++ }

        $s = Step $ir 'py_launcher_base'
        if ($s.skipped) { Skip "py launcher as base: $($s.skipped)" } else {
            $pyTruth = Python-Version $s.launcher
            $loc = Join-Path $s.location 'Scripts\python.exe'
            Check ($s.ok -and (Test-Path -LiteralPath $loc) -and $s.interpreter.version -eq $pyTruth) "py launcher as base interpreter: new environment $($s.interpreter.version) vs py default $pyTruth $($s.error)"
        }

        $s = Step $ir 'inherit_site_packages'
        $cfg = Read-Cfg $s.location
        Check ($s.ok -and $cfg['include-system-site-packages'] -eq 'true') "Inherit global site-packages: pyvenv.cfg include-system-site-packages = $($cfg['include-system-site-packages']) $($s.error)"

        $s = Step $ir 'existing_location_refused'
        Check ($s.ok) "an existing location is refused before anything runs: $($s.error)"

        $s = Step $ir 'missing_base_reports_error'
        Check ($s.ok -and $s.error) "a missing base interpreter fails with a message ($($s.ms) ms): $($s.error)"

        $s = Step $ir 'cancel'
        Start-Sleep -Seconds 2
        $left = Processes-Matching '.venv-cancel'
        Check ($s.ok -and $s.ms -lt 60000 -and -not $left.Count) "Cancel while python -m venv runs ends the task in $($s.ms) ms and leaves no process ($($left.Count) left): $($s.error)"
        foreach ($p in $left) { try { Stop-Process -Id $p.ProcessId -Force -ErrorAction SilentlyContinue } catch {} }

        $s = Step $ir 'new_uv'
        if ($s.skipped) { Skip "uv > New: $($s.skipped)" } else {
            Check ($s.ok -and (Test-Path -LiteralPath (Join-Path $project '.venv-uv\Scripts\python.exe'))) "uv > New ($($s.uv)) created Scripts\python.exe ($($s.ms) ms) $($s.error)"
        }

        $s = Step $ir 'wsl'
        if ($Distro) {
            if ($s) {
                Check ($s.ok) "WSL '$Distro' python3 added through Add Interpreter > WSL: $($s.interpreter.version) $($s.error)"
                if ($s.ok) { Check ($s.reselected.ok -and $s.reselected.interpreter.version -eq $s.interpreter.version) "the WSL interpreter is selected again from its configured entry: $($s.reselected.interpreter.version) $($s.reselected.error)" }
            } else { Note "FAIL  no WSL step in the report"; $fails++ }
        }

        $s = Step $ir 'catalogue'
        if ($s) {
            Check ($s.ok) "catalogue: named with a non-ASCII name, associated with the project, SDK saved, renamed, removed and hidden (saved $($s.saved), name '$($s.reloaded_name)', renamed '$($s.renamed)', removed $($s.removed), hidden $($s.hidden)) $($s.save_error)"
            Check (Under $s.registry_file $tmp) "the catalogue written is the isolated one: $($s.registry_file)"
        } else { Note "FAIL  catalogue step missing (environment creation failed)"; $fails++ }
    }
}
$catalogueAfter = if (Test-Path -LiteralPath $userCatalogue) { (Get-Item -LiteralPath $userCatalogue).LastWriteTimeUtc.Ticks } else { 0 }
Check ($catalogueBefore -eq $catalogueAfter) "your own RustPy interpreter catalogue ($userCatalogue) was not touched"
Note ""

# ============================================================================
Note "== 2. Web Browsers and Preview =="
# An Image File Execution Options "Debugger" for a browser's image name
# (MSEdgeRedirect registers one for msedge.exe) makes Windows start that
# program instead of the browser. Returns the Debugger command line or $null.
# With UseFilter set, a subkey whose FilterFullPath is $path applies first.
function Get-IfeoRedirect([string]$image, [string[]]$paths) {
    $key = "HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\$image"
    try { $own = Get-ItemProperty -LiteralPath $key -ErrorAction Stop } catch { return $null }
    if ($own.UseFilter) {
        $want = @($paths | Where-Object { $_ } | ForEach-Object { "$_".Trim().Trim('"').Replace('/', '\').ToLowerInvariant() })
        foreach ($sub in @(Get-ChildItem -LiteralPath $key -ErrorAction SilentlyContinue)) {
            $v = Get-ItemProperty -LiteralPath $sub.PSPath -ErrorAction SilentlyContinue
            if (-not $v -or -not "$($v.Debugger)".Trim() -or -not $v.FilterFullPath) { continue }
            if ($want -contains "$($v.FilterFullPath)".Trim().Trim('"').Replace('/', '\').ToLowerInvariant()) { return "$($v.Debugger)".Trim() }
        }
    }
    if ("$($own.Debugger)".Trim()) { return "$($own.Debugger)".Trim() }
    return $null
}
function Redirect-Reason([string]$browser, [string]$debugger) {
    $d = $debugger.Trim()
    if ($d.StartsWith('"')) { $exe = $d.Substring(1).Split('"')[0] }
    elseif ($d -match '^(.*?\.exe)') { $exe = $Matches[1] }
    else { $exe = ($d -split '\s+')[0] }
    $exe = Split-Path -Leaf $exe
    return "$browser launches are redirected by $exe (Image File Execution Options); RustPy cannot open pages in $browser on this machine."
}
$browsers = [ordered]@{ Edge = @('msedge.exe', 'Microsoft\Edge\Application\msedge.exe'); Chrome = @('chrome.exe', 'Google\Chrome\Application\chrome.exe'); Firefox = @('firefox.exe', 'Mozilla Firefox\firefox.exe') }
$truth = @{}
$redirects = [ordered]@{}
foreach ($name in $browsers.Keys) {
    $image, $rel = $browsers[$name]
    $paths = @()
    foreach ($hive in 'HKCU:', 'HKLM:') {
        $key = "$hive\Software\Microsoft\Windows\CurrentVersion\App Paths\$image"
        if (Test-Path -LiteralPath $key) {
            $v = (Get-Item -LiteralPath $key).GetValue('')
            if ($v) { $v = [Environment]::ExpandEnvironmentVariables("$v".Trim('"')); if (Test-Path -LiteralPath $v) { $paths += $v } }
        }
    }
    foreach ($base in $env:LOCALAPPDATA, $env:ProgramFiles, ${env:ProgramFiles(x86)}) {
        if ($base) { $c = Join-Path $base $rel; if (Test-Path -LiteralPath $c) { $paths += $c } }
    }
    $truth[$name] = @($paths | Select-Object -Unique)
    Note ("Windows reports {0}: {1}" -f $name, $(if ($truth[$name].Count) { $truth[$name] -join '; ' } else { 'not installed' }))
    $debugger = Get-IfeoRedirect $image $truth[$name]
    if ($debugger) {
        $redirects[$name] = Redirect-Reason $name $debugger
        Note "  Image File Execution Options Debugger for ${image}: $debugger"
        Note "  $($redirects[$name])"
    }
}
$fullReport['ifeo_redirects'] = $redirects
$wv2 = $null
foreach ($k in 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}', 'HKCU:\Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}') {
    if (Test-Path -LiteralPath $k) { $v = (Get-Item -LiteralPath $k).GetValue('pv'); if ($v -and $v -ne '0.0.0.0') { $wv2 = $v } }
}
Note "WebView2 runtime: $(if ($wv2) { $wv2 } else { 'not found' })"

$rustpyExe = Join-Path $here 'rustpy.exe'
$bArgs = @('--work', (Join-Path $tmp 'browser'))
if ($Gui) {
    if (Test-Path $rustpyExe) { $bArgs += @('--gui', $rustpyExe) } else { Note "FAIL  -Gui needs rustpy.exe next to this script"; $fails++ }
}
Note "Opening pages in headless browsers through RustPy's launcher$(if ($Gui) { ' and the RustPy window (WebView2 preview, ~20 s)' })..."
Note "(each browser has 60 s to load the page and 20 s to stop; the whole step is capped at 5 minutes)"
$br = Invoke-Helper 'windows_browser_acceptance.exe' $bArgs 300000
$fullReport['browsers'] = $br
if ($br) {
    foreach ($name in $browsers.Keys) {
        $d = $br.detection.$name
        if ($truth[$name].Count) {
            $hit = $false; foreach ($t in $truth[$name]) { if (Same $t $d.program) { $hit = $true } }
            Check ($d.exists -and $hit) "$name detected: RustPy resolves '$($d.configured)' to $($d.program)"
        } else {
            Check (-not $d.exists) "$name not installed and RustPy does not invent it ($($d.program))"
        }
    }
    Check ("$($br.system_plan)".StartsWith('Ok(System(')) "System browser entry hands the URL to Windows: $($br.system_plan)"
    Check (@($br.rejected_urls | Where-Object { -not $_ }).Count -eq 0) "javascript:, credential and control-character URLs are refused"
    if ($br.preview_server_error) { Note "FAIL  preview host did not start: $($br.preview_server_error)"; $fails++ }
    foreach ($run in @($br.open_in_browser)) {
        if ($run.skipped) { Skip "Open in browser with $($run.browser): $($run.skipped)"; continue }
        if ($redirects[$run.browser]) { Skip "Open in browser with $($run.browser): $($redirects[$run.browser])"; continue }
        Check ($run.loaded -and $run.javascript -and $run.stylesheet) "Open in browser with $($run.browser): page from the preview host loaded, JavaScript ran, stylesheet applied ($($run.load_ms) ms) $($run.error)"
        if (-not $run.loaded) { Note "  running before Stop: $($run.running_before_stop), status $($run.status); output: $(@($run.output_tail) -join ' | ')"; Note "  run run-chromium-diagnostic.ps1 for the launch details" }
        Check ($run.url_is_one_argument) "$($run.browser): the URL is passed as one argument"
        Start-Sleep -Seconds 1
        $left = Processes-Matching $run.profile_dir
        Check ($run.stopped -and -not $left.Count) "$($run.browser): Stop ended the browser's process tree ($($left.Count) processes left, status $($run.status))"
        foreach ($p in $left) { try { Stop-Process -Id $p.ProcessId -Force -ErrorAction SilentlyContinue } catch {} }
    }
    if ($br.open_url -and $redirects[$br.open_url.browser]) {
        Skip "Open URL with $($br.open_url.browser): $($redirects[$br.open_url.browser])"
    } elseif ($br.open_url) {
        $u = $br.open_url
        Check ($u.loaded -and $u.request -eq $u.expected_target) "Open URL with $($u.browser): the browser requested exactly $($u.expected_target) (got $($u.request))"
        Start-Sleep -Seconds 1
        $left = Processes-Matching $u.profile_dir
        Check ($u.stopped -and -not $left.Count) "Open URL: Stop ended the browser ($($left.Count) processes left)"
        foreach ($p in $left) { try { Stop-Process -Id $p.ProcessId -Force -ErrorAction SilentlyContinue } catch {} }
    } elseif ($br.open_url_skipped) { Skip "Open URL: $($br.open_url_skipped)"
    } elseif ($redirects.Count) { Skip "Open URL: $(@($redirects.Values) -join ' ')"
    } else { Skip "Open URL: no supported browser installed" }
    if ($Gui) {
        $w = $br.webview2
        if (-not $wv2) { Note "note: WebView2 runtime not found in the registry; the preview needs it" }
        Check ($w.loaded -and $w.javascript -and $w.stylesheet) "WebView2 built-in preview in the RustPy window loaded the page, ran JavaScript, applied CSS ($($w.load_ms) ms, UA: $($w.user_agent)) $($w.error)"
        Check ("$($w.user_agent)" -match 'Edg/') "the built-in preview is the Edge WebView2 engine"
        Check ($w.user_data_in_system_dir -and -not $w.user_data_beside_exe) "WebView2 keeps its data in RustPy's system folder, not beside rustpy.exe"
        Check (-not $w.killed_after_timeout) "the RustPy window closed itself after the check (exit $($w.exit))"
        if (-not $w.loaded) { foreach ($l in @($w.log)) { Note "  log: $l" } }
        $orphans = Processes-Matching (Join-Path $tmp 'browser')
        $orphans = @($orphans | Where-Object { $_.Name -match 'rustpy|msedgewebview2' })
        Check (-not $orphans.Count) "no RustPy or WebView2 process left ($($orphans.Count))"
        foreach ($p in $orphans) { try { Stop-Process -Id $p.ProcessId -Force -ErrorAction SilentlyContinue } catch {} }
    } else {
        Skip "WebView2 built-in preview (run again with -Gui; it opens the RustPy window for about 20 seconds)"
    }
}
Note ""

# ============================================================================
Note "== 3. MSI package =="
$wix = Get-Command wix -ErrorAction SilentlyContinue
$dotnet = Get-Command dotnet -ErrorAction SilentlyContinue
$wxs = Join-Path $here 'rustpy.wxs'
$notices = Join-Path $here 'THIRD-PARTY-NOTICES.txt'
if (-not $wix) {
    if ($dotnet) {
        Skip "WiX is not installed. Install it with:  dotnet tool install --global wix --version 5.0.2   (then open a new PowerShell window and run this script again)"
    } else {
        Skip "WiX and the .NET SDK are not installed. Install them with:  winget install Microsoft.DotNet.SDK.8   then   dotnet tool install --global wix --version 5.0.2   (new PowerShell window, then run this script again)"
    }
} elseif (-not (Test-Path $rustpyExe) -or -not (Test-Path $wxs)) {
    Note "FAIL  rustpy.exe or rustpy.wxs missing from the pack"; $fails++
} else {
    $wixVersion = "$((Invoke-Tool $wix.Source @('--version')).Out | Select-Object -First 1)"
    Note "WiX: $($wix.Source) $wixVersion"
    $version = '0.1.0'
    if (Test-Path $packInfo) { foreach ($l in Get-Content $packInfo) { if ($l -match '^version:\s*(\S+)') { $version = ($Matches[1] -split '[-+]')[0] } } }
    $msiDir = Join-Path $tmp 'msi'
    New-Item -ItemType Directory -Force $msiDir | Out-Null
    $marker = Join-Path $msiDir 'rustpy-install.kind'
    Set-Content -LiteralPath $marker -Value 'msi' -Encoding Ascii
    $msiPath = Join-Path $msiDir "rustpy-$version-windows-x64.msi"
    $build = Invoke-Tool $wix.Source @('build', $wxs, '-arch', 'x64', '-d', "Version=$version", '-d', "BinDir=$here", '-d', "Marker=$marker", '-d', "Notices=$notices", '-o', $msiPath) 600000
    $build.Out + $build.Err | Out-File -Encoding utf8 (Join-Path $msiDir 'build.txt')
    $built = ($build.Code -eq 0 -and (Test-Path -LiteralPath $msiPath))
    Check $built "wix build rustpy.wxs -> $(Split-Path -Leaf $msiPath) (exit $($build.Code)) $(($build.Out + $build.Err | Select-Object -Last 4) -join ' | ')"
    if (-not $built -and (($build.Out + $build.Err) -join ' ') -match 'EULA|OSMF') {
        Note "  this WiX release requires accepting its EULA; to stay on WiX 5 run:  dotnet tool update --global wix --version 5.0.2"
    }
    if ($built) {
        $val = Invoke-Tool $wix.Source @('msi', 'validate', $msiPath) 600000
        $val.Out + $val.Err | Out-File -Encoding utf8 (Join-Path $msiDir 'validate.txt')
        $iceErrors = @(($val.Out + $val.Err) | Where-Object { $_ -match 'error' })
        $iceWarnings = @(($val.Out + $val.Err) | Where-Object { $_ -match 'warning' })
        Check ($val.Code -eq 0) "ICE validation (wix msi validate): exit $($val.Code), $($iceErrors.Count) error line(s), $($iceWarnings.Count) warning line(s)"
        foreach ($l in ($iceErrors + $iceWarnings | Select-Object -First 15)) { Note "  $l" }

        # Inspect the package tables through Windows Installer itself.
        try {
            $installer = New-Object -ComObject WindowsInstaller.Installer
            # COM late binding rejects PowerShell-wrapped values (DISP_E_TYPEMISMATCH):
            # pass plain [string]/[int] arguments.
            $db = $installer.GetType().InvokeMember('OpenDatabase', 'InvokeMethod', $null, $installer, [object[]]@([string]$msiPath, [int]0))
            $query = {
                param($sql)
                $view = $db.GetType().InvokeMember('OpenView', 'InvokeMethod', $null, $db, [object[]]@([string]$sql))
                [void]$view.GetType().InvokeMember('Execute', 'InvokeMethod', $null, $view, $null)
                $rows = @()
                while ($true) {
                    $rec = $view.GetType().InvokeMember('Fetch', 'InvokeMethod', $null, $view, $null)
                    if (-not $rec) { break }
                    $rows += $rec.GetType().InvokeMember('StringData', 'GetProperty', $null, $rec, [object[]]@([int]1))
                }
                [void]$view.GetType().InvokeMember('Close', 'InvokeMethod', $null, $view, $null)
                [void][System.Runtime.InteropServices.Marshal]::FinalReleaseComObject($view)
                return $rows
            }
            $sinfo = $db.GetType().InvokeMember('SummaryInformation', 'GetProperty', $null, $db, [object[]]@([int]0))
            $wordCount = [int]$sinfo.GetType().InvokeMember('Property', 'GetProperty', $null, $sinfo, [object[]]@([int]15))
            Check (($wordCount -band 8) -ne 0) "per-user package: no elevation required (Word Count $wordCount)"
            # Non-advertised ProgIds (Advertise is off) are written to the Registry
            # table; there is no Extension table, so look for the class keys there.
            $regKeys = @(& $query 'SELECT `Key` FROM `Registry`')
            $ext = @('py', 'pyi', 'ipynb' | Where-Object { $e = $_; @($regKeys | Where-Object { $_ -match ('(^|\\)\.' + $e + '$') }).Count -gt 0 })
            Check ($ext.Count -eq 3) "file associations in the package (Registry table class keys): .$($ext -join ', .')"
            $files = & $query 'SELECT `FileName` FROM `File`'
            Check (@($files | Where-Object { $_ -match 'rustpy\.exe' }).Count -eq 1) "rustpy.exe is in the File table ($($files -join ', '))"
            $shortcuts = & $query 'SELECT `Name` FROM `Shortcut`'
            Check (@($shortcuts).Count -ge 1) "Start menu shortcut in the package ($($shortcuts -join ', '))"
        } catch { Note "FAIL  could not inspect the MSI tables: $_"; $fails++ }
        finally {
            # Release Windows Installer's handle on the .msi so the temporary folder can be removed.
            foreach ($o in @($sinfo, $db, $installer)) { if ($o) { try { [void][System.Runtime.InteropServices.Marshal]::FinalReleaseComObject($o) } catch {} } }
            $sinfo = $null; $db = $null; $installer = $null
            [System.GC]::Collect(); [System.GC]::WaitForPendingFinalizers()
        }

        # ---- per-user install / uninstall into the temporary folder ----
        $upgradeCode = '{418E653B-A5FC-4AA9-82F3-25A3AADF7EA4}'
        $installer = New-Object -ComObject WindowsInstaller.Installer
        $related = { @($installer.RelatedProducts($upgradeCode)) }
        $classes = 'HKCU:\Software\Classes'
        $owned = @("HKCU:\Software\RustPy", "$classes\Applications\rustpy.exe", "$classes\*\shell\RustPy", "$classes\Directory\shell\RustPy", "$classes\Directory\Background\shell\RustPy", "$classes\RustPy.Python", "$classes\RustPy.PythonStub", "$classes\RustPy.Notebook")
        $assoc = @("$classes\.py", "$classes\.pyi", "$classes\.ipynb")
        $shortcut = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\RustPy.lnk'
        $blockers = @()
        if ((& $related).Count) { $blockers += "a RustPy MSI is already installed" }
        foreach ($k in $owned + $assoc) { if (Test-Path -LiteralPath $k) { $blockers += "$k exists" } }
        if (Test-Path -LiteralPath $shortcut) { $blockers += "$shortcut exists" }
        $installDir = Join-Path $tmp 'msi-install\RustPy'
        $manual = "msiexec /i `"$msiPath`" /qn INSTALLFOLDER=`"$installDir`""
        if ($SkipMsiInstall) {
            Skip "MSI install/uninstall (-SkipMsiInstall). Manual test: $manual   then   msiexec /x `"$msiPath`" /qn"
        } elseif ($blockers.Count) {
            Skip "MSI install/uninstall: would touch your existing setup ($($blockers -join '; ')). Manual test: $manual   then   msiexec /x `"$msiPath`" /qn"
        } else {
            $envKey = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
            $pathBefore = $envKey.GetValue('Path', $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
            $pathKind = if ($null -ne $pathBefore) { $envKey.GetValueKind('Path') } else { $null }
            $programs = Join-Path $env:LOCALAPPDATA 'Programs'
            $programsExisted = Test-Path -LiteralPath $programs
            $msiInstalled = $true
            $inst = Start-Process msiexec.exe -ArgumentList @('/i', "`"$msiPath`"", '/qn', '/norestart', "INSTALLFOLDER=`"$installDir`"", '/l*v', "`"$msiDir\install.log`"") -Wait -PassThru
            Check ($inst.ExitCode -eq 0) "msiexec /i (per user, silent, into the temporary folder): exit $($inst.ExitCode)"
            $exeInstalled = Join-Path $installDir 'rustpy.exe'
            Check (Test-Path -LiteralPath $exeInstalled) "rustpy.exe installed at $exeInstalled"
            Check ((& $related).Count -eq 1) "the product is registered with Windows Installer"
            $kind = (Get-ItemProperty -LiteralPath 'HKCU:\Software\RustPy' -ErrorAction SilentlyContinue).InstallKind
            Check ($kind -eq 'msi') "HKCU\Software\RustPy InstallKind = $kind"
            $pyProg = (Get-Item -LiteralPath "$classes\.py" -ErrorAction SilentlyContinue).GetValue('')
            Check ($pyProg -eq 'RustPy.Python') ".py is associated with RustPy.Python ($pyProg)"
            $openCmd = (Get-Item -LiteralPath "$classes\RustPy.Python\shell\open\command" -ErrorAction SilentlyContinue).GetValue('')
            Check ("$openCmd".ToLowerInvariant().Contains((Norm $exeInstalled))) ".py open command runs the installed rustpy.exe: $openCmd"
            $ctx = (Get-Item -LiteralPath "$classes\*\shell\RustPy\command" -ErrorAction SilentlyContinue).GetValue('')
            Check ("$ctx".ToLowerInvariant().Contains((Norm $exeInstalled))) "Explorer context menu 'Open with RustPy': $ctx"
            $pathNow = $envKey.GetValue('Path', $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
            Check ("$pathNow".ToLowerInvariant().Contains((Norm $installDir))) "the install folder was appended to your user PATH"
            Check (Test-Path -LiteralPath $shortcut) "Start menu shortcut created"

            $un = Start-Process msiexec.exe -ArgumentList @('/x', "`"$msiPath`"", '/qn', '/norestart', '/l*v', "`"$msiDir\uninstall.log`"") -Wait -PassThru
            Check ($un.ExitCode -eq 0) "msiexec /x: exit $($un.ExitCode)"
            $msiInstalled = ($un.ExitCode -ne 0)
            Check ((& $related).Count -eq 0) "the product is no longer registered"
            $leftKeys = @($owned + $assoc | Where-Object { Test-Path -LiteralPath $_ })
            Check (-not $leftKeys.Count) "all RustPy registry keys and associations removed ($($leftKeys -join ', '))"
            Check (-not (Test-Path -LiteralPath $exeInstalled) -and -not (Test-Path -LiteralPath $installDir)) "install folder removed"
            Check (-not (Test-Path -LiteralPath $shortcut)) "Start menu shortcut removed"
            $pathAfter = $envKey.GetValue('Path', $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
            $pathRestored = ("$pathAfter" -eq "$pathBefore")
            Check $pathRestored "your user PATH is exactly as before"
            if (-not $pathRestored) {
                if ($null -eq $pathBefore) { $envKey.DeleteValue('Path', $false) } else { $envKey.SetValue('Path', $pathBefore, $pathKind) }
                Note "  restored your user PATH to its previous value"
            }
            foreach ($k in $leftKeys) { Remove-Item -LiteralPath $k -Recurse -Force -ErrorAction SilentlyContinue; Note "  removed leftover $k" }
            if ($programsExisted -and -not (Test-Path -LiteralPath $programs)) { New-Item -ItemType Directory -Force $programs | Out-Null; Note "  re-created $programs" }
            $envKey.Close()
        }
    }
}
Note ""
} catch {
    Note "FAIL  the script stopped unexpectedly: $_ $($_.InvocationInfo.PositionMessage)"
    $fails++
} finally {
    if ($msiInstalled -and $msiPath) {
        Note "cleaning up: uninstalling the test MSI"
        Start-Process msiexec.exe -ArgumentList @('/x', "`"$msiPath`"", '/qn', '/norestart') -Wait | Out-Null
    }
    $fullReport | ConvertTo-Json -Depth 12 | Out-File -Encoding utf8 (Join-Path $here 'windows-acceptance-2-report.json')
    if ($KeepTemp) { Note "kept $tmp" } else {
        Start-Sleep -Seconds 1
        Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
        if (Test-Path -LiteralPath $tmp) {
            Start-Sleep -Seconds 3
            Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
        }
        Note "temporary folder removed: $(-not (Test-Path -LiteralPath $tmp))"
    }
}

Note ("RESULT: " + $(if ($fails) { "$fails check(s) FAILED" } else { "all checks passed" }) + $(if ($skips) { ", $skips skipped" } else { '' }))
$summary | Out-File -Encoding utf8 (Join-Path $here 'windows-acceptance-2-summary.txt')
Write-Host "`nSaved windows-acceptance-2-summary.txt and windows-acceptance-2-report.json in $here"
exit $fails
