# Run on a disposable Windows runner before adding Mesa. Verify the actual
# adapter selected by the app and a completed window capture, not just its exit.
param(
    [Parameter(Mandatory = $true)][string]$Exe,
    [Parameter(Mandatory = $true)][string]$Out
)
$ErrorActionPreference = 'Stop'
$Exe = (Resolve-Path -LiteralPath $Exe).Path
$Out = (New-Item -ItemType Directory -Path $Out -Force).FullName
foreach ($mode in 'forced', 'automatic') {
    $run = (New-Item -ItemType Directory -Path (Join-Path $Out $mode)).FullName
    $trace = Join-Path $run 'trace.jsonl'
    $shot = Join-Path $run 'window.png'
    $start = [Diagnostics.ProcessStartInfo]::new($Exe)
    $start.UseShellExecute = $false
    foreach ($arg in '--new-window', '--welcome', '--screenshot', $shot) {
        $start.ArgumentList.Add($arg)
    }
    if ($mode -eq 'forced') { $start.ArgumentList.Add('--software-rendering') }
    $start.Environment.Remove('RUSTPHP_SOFTWARE_RENDERING_RETRY') | Out-Null
    $start.Environment['RUSTPHP_PERFORMANCE_TRACE'] = $trace
    $start.Environment['RUSTPHP_SMOKE_DELAY'] = '3'
    $start.Environment['RUSTPHP_SMOKE_DEADLINE'] = '60'
    foreach ($key in 'CONFIG', 'SYSTEM', 'LOG') {
        $start.Environment["RUSTPHP_${key}_DIR"] = (Join-Path $run $key)
    }
    $process = [Diagnostics.Process]::Start($start)
    try {
        if (-not $process.WaitForExit(120000)) {
            $process.Kill($true)
            throw "$mode renderer timed out"
        }
        if ($process.ExitCode -ne 0 -or (Get-Item $shot).Length -lt 1000) {
            throw "$mode renderer failed to capture a window (exit $($process.ExitCode))"
        }
        $records = @(Get-Content $trace | ForEach-Object { $_ | ConvertFrom-Json } |
            Where-Object kind -eq 'renderer')
        if ($records.Count -ne 1) { throw "Missing or ambiguous renderer data for $mode" }
        $adapter = $records[0].data
        Write-Host "$mode renderer: $($adapter | ConvertTo-Json -Compress)"
        if ($mode -eq 'automatic' -and $adapter.backend -eq 'glow') {
            Write-Host 'OpenGL available on this runner. Automatic fallback remains unverified.'
            continue
        }
        if ($adapter.backend -ne 'Dx12' -or $adapter.device_type -ne 'Cpu') {
            throw "$mode expected a Direct3D 12 CPU adapter"
        }
        if (($mode -eq 'automatic') -ne ($records[0].pid -ne $process.Id)) {
            throw "$mode renderer used an unexpected process (retry guard)"
        }
    } finally { $process.Dispose() }
}
