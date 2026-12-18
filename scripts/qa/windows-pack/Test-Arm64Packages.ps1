# Disposable native Windows Arm runner only; installs and removes both installers.
param([Parameter(Mandatory=$true)][string]$Pack,
      [Parameter(Mandatory=$true)][string]$Out)
$ErrorActionPreference = 'Stop'
if ([Runtime.InteropServices.RuntimeInformation]::OSArchitecture -ne 'Arm64') { throw 'Native Arm64 host required' }
$Pack = (Resolve-Path $Pack).Path
$Out = (New-Item -ItemType Directory -Force $Out).FullName
function Single($pattern) {
    $files = @(Get-ChildItem (Join-Path $Pack $pattern))
    if ($files.Count -ne 1) { throw "Expected one $pattern" }
    return $files[0].FullName
}
function ArmExe($path) {
    $stream = [IO.File]::OpenRead($path)
    $reader = [IO.BinaryReader]::new($stream)
    try {
        if ($reader.ReadUInt16() -ne 0x5A4D) { throw 'Missing MZ header' }
        $stream.Position = 0x3c
        $offset = $reader.ReadUInt32()
        $stream.Position = $offset
        if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne 0xAA64) {
            throw "Not a native Arm64 PE: $path"
        }
    } finally { $reader.Dispose() }
    $version = & $path --headless --version | Out-String
    if ($LASTEXITCODE -ne 0 -or $version -notmatch 'RustPHP') { throw "CLI failed: $path" }
}
function Run($exe, $arguments) {
    $p = Start-Process -FilePath $exe -ArgumentList $arguments -PassThru
    if (-not $p.WaitForExit(300000)) { $p.Kill($true); throw "Timed out: $exe" }
    if ($p.ExitCode -notin 0,3010) { throw "$exe exited $($p.ExitCode)" }
}
$portable = Join-Path $Out 'portable'
Expand-Archive -LiteralPath (Single '*-arm64-portable.zip') -DestinationPath $portable
ArmExe (Join-Path $portable 'rustphp.exe')
& "$PSScriptRoot/Test-SoftwareRenderer.ps1" -Exe (Join-Path $portable 'rustphp.exe') -Out (Join-Path $Out 'gui')
$msi = Single '*-arm64.msi'
$msiDir = Join-Path $Out 'msi-installed'
Run msiexec.exe @('/i', "`"$msi`"", '/qn', '/norestart', "INSTALLFOLDER=`"$msiDir`"", '/l*v', "`"$Out/msi-install.log`"")
try {
    ArmExe (Join-Path $msiDir 'rustphp.exe')
    if ((Get-Content (Join-Path $msiDir 'rustphp-install.kind') -Raw).Trim() -ne 'msi') { throw 'Wrong MSI marker' }
} finally { Run msiexec.exe @('/x', "`"$msi`"", '/qn', '/norestart') }
if (Test-Path (Join-Path $msiDir 'rustphp.exe')) { throw 'MSI uninstall left executable' }
$innoDir = Join-Path $Out 'inno-installed'
try {
    Run (Single '*-arm64-setup.exe') @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/CURRENTUSER', "/DIR=`"$innoDir`"")
    ArmExe (Join-Path $innoDir 'rustphp.exe')
} finally {
    $uninstall = Join-Path $innoDir 'unins000.exe'
    if (Test-Path $uninstall) { Run $uninstall @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART') }
}
if (Test-Path (Join-Path $innoDir 'rustphp.exe')) { throw 'Inno uninstall left executable' }
'Native Arm64 portable GUI, MSI and Inno checks passed' | Set-Content (Join-Path $Out 'summary.txt')
