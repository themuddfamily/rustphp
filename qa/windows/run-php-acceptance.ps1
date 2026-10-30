# Native Windows PHP-only acceptance. No installations, registry writes or GUI.
# powershell -ExecutionPolicy Bypass -File .\run-php-acceptance.ps1 -Php C:\php\php.exe
param([string]$Php = '', [switch]$KeepTemp)
$ErrorActionPreference = 'Stop'
$rows = New-Object System.Collections.Generic.List[object]
$commands = New-Object System.Collections.Generic.List[object]
$work = Join-Path ([IO.Path]::GetTempPath()) ('rustphp-php-' + [guid]::NewGuid().ToString('N'))
$envNames = @('RUSTPHP_CONFIG_DIR', 'RUSTPHP_SYSTEM_DIR', 'RUSTPHP_LOG_DIR', 'RUSTPHP_TRUST_ALL', 'CARGO_BUILD_JOBS', 'RAYON_NUM_THREADS', 'RUST_TEST_THREADS', 'RUSTPHP_BACKGROUND_THREADS')
$oldEnvironment = @{}
function Check([bool]$ok, [string]$name) {
    $rows.Add([pscustomobject]@{ name = $name; pass = $ok })
    $status = if ($ok) { 'PASS' } else { 'FAIL' }
    Write-Host "$status  $name"
}
function Quote-Arg([string]$value) {
    if ($value -and $value -notmatch '[\s"]') { return $value }
    return '"' + ($value -replace '(\\*)"', '$1$1\"' -replace '(\\+)$', '$1$1') + '"'
}
function Run([string]$exe, [string[]]$arguments) {
    $start = New-Object Diagnostics.ProcessStartInfo
    $start.FileName = $exe
    $start.Arguments = (($arguments | ForEach-Object { Quote-Arg $_ }) -join ' ')
    $start.WorkingDirectory = $work
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $start.RedirectStandardInput = $true
    $process = [Diagnostics.Process]::Start($start)
    try {
        $process.StandardInput.Close()
        try { $process.PriorityClass = [Diagnostics.ProcessPriorityClass]::BelowNormal } catch {}
        # At most two allowed processor bits, including systems whose affinity
        # excludes CPU 0/1. Native jobs in this pack do not spawn build workers.
        try {
            $mask = $process.ProcessorAffinity.ToInt64()
            $limited = [int64]0; $count = 0
            for ($i = 0; $i -lt 63 -and $count -lt 2; $i++) {
                $bit = [int64]1 -shl $i
                if (($mask -band $bit) -ne 0) { $limited = $limited -bor $bit; $count++ }
            }
            if ($limited -ne 0) { $process.ProcessorAffinity = [IntPtr]$limited }
        } catch {}
        $stdout = $process.StandardOutput.ReadToEndAsync()
        $stderr = $process.StandardError.ReadToEndAsync()
        if (-not $process.WaitForExit(120000)) {
            try { $process.Kill() } catch {}
            throw "Timeout: $exe"
        }
        $result = [pscustomobject]@{
            exe = $exe; arguments = $arguments; exit = $process.ExitCode
            stdout = $stdout.GetAwaiter().GetResult(); stderr = $stderr.GetAwaiter().GetResult()
        }
        $commands.Add($result)
        return $result
    } finally { $process.Dispose() }
}
function Write-Utf8([string]$path, [string]$text) {
    [IO.File]::WriteAllText($path, $text, (New-Object Text.UTF8Encoding($false)))
}
try {
    if ([Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT) { throw 'Native Windows required' }
    New-Item -ItemType Directory -Path $work | Out-Null
    foreach ($name in $envNames) { $oldEnvironment[$name] = [Environment]::GetEnvironmentVariable($name, 'Process') }
    $env:RUSTPHP_CONFIG_DIR = Join-Path $work 'config'
    $env:RUSTPHP_SYSTEM_DIR = Join-Path $work 'system'
    $env:RUSTPHP_LOG_DIR = Join-Path $work 'logs'
    $env:CARGO_BUILD_JOBS = '2'
    $env:RAYON_NUM_THREADS = '2'
    $env:RUST_TEST_THREADS = '2'
    $env:RUSTPHP_BACKGROUND_THREADS = '2'
    Remove-Item Env:RUSTPHP_TRUST_ALL -ErrorAction SilentlyContinue
    # Validate the exact staged pack, including DLLs and scripts, before running.
    foreach ($line in Get-Content -LiteralPath (Join-Path $PSScriptRoot 'SHA256SUMS')) {
        if ($line -notmatch '^([a-f0-9]{64})  (.+)$') { throw 'Malformed checksum manifest' }
        $expected = $Matches[1]; $name = $Matches[2]
        if ([IO.Path]::GetFileName($name) -ne $name) { throw 'Non-local manifest path' }
        $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $PSScriptRoot $name)).Hash
        if ($actual -ne $expected) { throw "Checksum mismatch: $name" }
    }
    $exe = Join-Path $PSScriptRoot 'rustphp.exe'
    $helper = Join-Path $PSScriptRoot 'windows_php_acceptance.exe'
    $version = Run $exe @('--headless', '--version')
    Check ($version.exit -eq 0 -and $version.stdout -match 'RustPHP') 'Native launcher identity'
    $icon = Run (Join-Path $PSHOME 'powershell.exe') @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', (Join-Path $PSScriptRoot 'check-native-icon.ps1'), '-Exe', $exe)
    Check ($icon.exit -eq 0) 'Native PE resources and Explorer icon extraction'
    if (-not $Php) {
        $found = Get-Command php.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
        if ($found) { $Php = $found.Source }
    }
    if (-not $Php -or -not (Test-Path -LiteralPath $Php -PathType Leaf)) { throw 'Supply -Php with an installed, trusted php.exe path' }
    $Php = (Resolve-Path -LiteralPath $Php).Path
    $native = Run $helper @('--work', $work, '--php', $Php)
    Check ($native.exit -eq 0) 'PHP backend helper runs'
    $backend = $native.stdout | ConvertFrom-Json
    Check ($backend.os -eq 'windows' -and -not $backend.python_enabled) 'PHP-only native project backend'
    $direct = Run $Php @('-r', 'echo json_encode(array("version"=>PHP_VERSION,"id"=>PHP_VERSION_ID,"sapi"=>PHP_SAPI,"ini"=>php_ini_loaded_file()));')
    Check ($direct.exit -eq 0) 'Selected PHP interpreter runs independently'
    $oracle = $direct.stdout | ConvertFrom-Json
    Check ($backend.probe.info.version -eq $oracle.version -and $backend.probe.info.version_id -eq $oracle.id -and $backend.probe.info.sapi -eq $oracle.sapi) 'IDE probe matches PHP version, ID and SAPI'
    Check ($backend.probe.info.ini_loaded -eq $oracle.ini -or (-not $backend.probe.info.ini_loaded -and -not $oracle.ini)) 'IDE probe matches loaded php.ini'
    $discovered = @($backend.discovered | ForEach-Object { [IO.Path]::GetFullPath($_.path).TrimEnd('\').ToLowerInvariant() })
    foreach ($directory in ($env:PATH -split ';' | Where-Object { $_ })) {
        $candidate = Join-Path $directory 'php.exe'
        if (Test-Path -LiteralPath $candidate -PathType Leaf) {
            Check ($discovered -contains [IO.Path]::GetFullPath($candidate).TrimEnd('\').ToLowerInvariant()) "Discovery includes the first PATH interpreter $candidate"
            # Discovery intentionally deduplicates later aliases to the same
            # physical binary; the first PATH candidate is authoritative.
            break
        }
    }
    $project = Join-Path $work 'PHP project λ'
    New-Item -ItemType Directory -Path $project | Out-Null
    Write-Utf8 (Join-Path $project 'composer.json') '{"name":"rustphp/windows-acceptance","autoload":{"psr-4":{"Acceptance\\":"src/"}}}'
    $source = Join-Path $project 'format.php'
    Write-Utf8 $source "<?php`r`nfunction sum(`$a,`$b){return `$a+`$b;}`r`n"
    $original = [IO.File]::ReadAllText($source)
    $dry = Run $exe @('--headless', 'format', '-dry', $source)
    Check ($dry.exit -eq 1 -and [IO.File]::ReadAllText($source) -ceq $original) 'PHP format dry-run reports changes without writing'
    $format = Run $exe @('--headless', 'format', $source)
    Check ($format.exit -eq 0 -and [IO.File]::ReadAllText($source) -cne $original) 'Native PHP formatter writes the Windows path'
    $stable = [IO.File]::ReadAllText($source)
    $again = Run $exe @('--headless', 'format', '-dry', $source)
    Check ($again.exit -eq 0 -and [IO.File]::ReadAllText($source) -ceq $stable) 'PHP formatting is idempotent'
    $lint = Run $Php @('-l', $source)
    Check ($lint.exit -eq 0) 'PHP accepts the formatted program'
    Write-Utf8 (Join-Path $project 'broken.php') "<?php`r`nfunction broken( {`r`n"
    $reports = Join-Path $work 'reports'
    $inspect = Run $exe @('--headless', 'inspect', $project, 'Project Default', $reports, '-format', 'sarif')
    Check ($inspect.exit -eq 1) 'PHP inspection reports an error exit code'
    $sarif = Get-Content -Raw -LiteralPath (Join-Path $reports 'results.sarif') | ConvertFrom-Json
    $results = @($sarif.runs[0].results)
    Check ($sarif.version -eq '2.1.0' -and @($results | Where-Object { $_.ruleId -eq 'PhpSyntaxError' -and $_.locations[0].physicalLocation.artifactLocation.uri -match 'broken.php' }).Count -gt 0) 'SARIF contains the native PHP syntax diagnostic and Windows source location'
} catch {
    Check $false $_.Exception.Message
} finally {
    foreach ($name in $oldEnvironment.Keys) { [Environment]::SetEnvironmentVariable($name, $oldEnvironment[$name], 'Process') }
    $report = [pscustomobject]@{ work = $work; checks = @($rows.ToArray()); commands = @($commands.ToArray()) }
    $report | ConvertTo-Json -Depth 20 | Set-Content -Encoding UTF8 -LiteralPath (Join-Path $PSScriptRoot 'php-acceptance-report.json')
    $rows | ForEach-Object { $(if ($_.pass) { 'PASS' } else { 'FAIL' }) + '  ' + $_.name } | Set-Content -Encoding UTF8 -LiteralPath (Join-Path $PSScriptRoot 'php-acceptance-summary.txt')
    if (-not $KeepTemp -and (Test-Path -LiteralPath $work)) { Remove-Item -Recurse -Force -LiteralPath $work }
}
if (@($rows | Where-Object { -not $_.pass }).Count -gt 0) { exit 1 }
