# Downloads the current NVDA release and unpacks a portable copy (nothing is
# installed system-wide). Prints the path of the portable nvda.exe, or nothing
# when NVDA could not be obtained. Used by accept-windows-perf-a11y.yml.
param([Parameter(Mandatory)][string]$Destination)
$ErrorActionPreference = 'Continue'
$download = Join-Path $env:RUNNER_TEMP 'nvda-download'
New-Item -ItemType Directory -Force $download | Out-Null
$installer = $null
$tag = (gh release view -R nvaccess/nvda --json tagName -q .tagName 2>$null)
Write-Host "NVDA latest release tag: $tag"
gh release download -R nvaccess/nvda --pattern 'nvda_*.exe' -D $download 2>$null
$installer = Get-ChildItem $download -Filter 'nvda_*.exe' -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $installer -and $tag) {
    $version = $tag -replace '^release-', ''
    foreach ($url in @("https://download.nvaccess.org/releases/$version/nvda_$version.exe",
                       "https://www.nvaccess.org/download/nvda/releases/$version/nvda_$version.exe")) {
        try {
            $target = Join-Path $download "nvda_$version.exe"
            Invoke-WebRequest -Uri $url -OutFile $target -UseBasicParsing
            if ((Get-Item $target).Length -gt 10MB) { $installer = Get-Item $target; break }
        } catch { Write-Host "download failed: $url ($_)" }
    }
}
if ($installer) {
    Write-Host "NVDA launcher: $($installer.Name) ($($installer.Length) bytes)"
    $p = Start-Process $installer.FullName -ArgumentList '--create-portable-silent', "--portable-path=$Destination" -PassThru
    if (-not $p.WaitForExit(300000)) { $p.Kill(); Write-Host 'portable copy timed out' }
    # The launcher may hand over to a child process: wait for the copy to appear.
    for ($i = 0; $i -lt 120 -and -not (Test-Path (Join-Path $Destination 'nvda.exe')); $i++) { Start-Sleep 1 }
    Start-Sleep 5
}
if (-not (Test-Path (Join-Path $Destination 'nvda.exe'))) {
    Write-Host 'portable copy unavailable; trying Chocolatey'
    choco install nvda -y --no-progress | Out-Host
    Get-Process nvda -ErrorAction SilentlyContinue | Stop-Process -Force
    foreach ($dir in @("${env:ProgramFiles(x86)}\NVDA", "$env:ProgramFiles\NVDA")) {
        if (Test-Path (Join-Path $dir 'nvda.exe')) { $Destination = $dir; break }
    }
}
$exe = Join-Path $Destination 'nvda.exe'
if (Test-Path $exe) {
    Get-Process nvda -ErrorAction SilentlyContinue | Stop-Process -Force
    Write-Host "NVDA: $exe $((Get-Item $exe).VersionInfo.ProductVersion)"
    "NVDA_EXE=$exe" | Out-File -FilePath $env:GITHUB_ENV -Append -Encoding utf8
} else {
    Write-Host 'NVDA is not available on this runner'
}
