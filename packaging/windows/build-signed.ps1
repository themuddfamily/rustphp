#Requires -Version 5.1
# Standalone release packages only. The Microsoft Store has its own signing flow.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidateSet('x86_64-pc-windows-msvc','aarch64-pc-windows-msvc')][string]$Target,
    [Parameter(Mandatory)][ValidatePattern('^[0-9A-Fa-f]{40}$')][string]$Thumbprint,
    [Parameter(Mandatory)][uri]$TimestampUrl,
    [Parameter(Mandatory)][string]$OutDir,
    [switch]$NoBuild
)
$ErrorActionPreference = 'Stop'
if (-not $TimestampUrl.IsAbsoluteUri -or $TimestampUrl.Scheme -notin 'https','http' -or $TimestampUrl.UserInfo) {
    throw 'Provide an absolute RFC 3161 timestamp service URL without credentials.'
}
$destination = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutDir)
if (Test-Path -LiteralPath $destination) { throw 'Choose a new output directory for signed packages.' }
$signTool = (Get-Command signtool.exe -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source
function Set-ReleaseSignature([string]$File) {
    & $signTool sign /sha1 $Thumbprint /fd SHA256 /tr $TimestampUrl.AbsoluteUri /td SHA256 $File
    if ($LASTEXITCODE) { throw "SignTool failed to sign $File" }
    & $signTool verify /pa /tw $File
    if ($LASTEXITCODE) { throw "SignTool verification failed for $File" }
    $sig = Get-AuthenticodeSignature -LiteralPath $File
    if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Thumbprint -ne $Thumbprint -or
        -not $sig.TimeStamperCertificate) {
        throw "Missing timestamp, untrusted signature or unexpected signer for $File"
    }
}
$previousTarget = $env:CARGO_TARGET_DIR
Push-Location (Join-Path $PSScriptRoot '../..')
$stage = $null
try {
    if (-not $NoBuild) {
        & cargo build --locked --release -p rustphp --target $Target --features native-web-preview
        if ($LASTEXITCODE) { throw 'Cargo failed' }
    }
    $targetRoot = if ($previousTarget) { $previousTarget } else { 'target' }
    $source = (Resolve-Path -LiteralPath (Join-Path $targetRoot "$Target/release/rustphp.exe")).Path
    # Never alter the shared Cargo executable or reuse a stale installer.
    $stage = (New-Item -ItemType Directory -Path "$destination.$([guid]::NewGuid()).tmp").FullName
    $env:CARGO_TARGET_DIR = $stage
    $bin = (New-Item -ItemType Directory -Path (Join-Path $stage "$Target/release")).FullName
    $exe = Join-Path $bin 'rustphp.exe'
    Copy-Item -LiteralPath $source -Destination $exe
    Set-ReleaseSignature $exe
    & "$PSScriptRoot/build.ps1" -Target $Target -NoBuild
    & "$PSScriptRoot/build-msi.ps1" -Target $Target -NoBuild
    $packages = (New-Item -ItemType Directory -Path (Join-Path $stage 'signed')).FullName
    foreach ($pattern in '*-setup.exe','*.msi','*-portable.zip') {
        $files = @(Get-ChildItem -LiteralPath (Join-Path $stage 'windows') -Filter $pattern -File)
        if ($files.Count -ne 1) { throw "Expected exactly one $pattern" }
        $file = $files[0].FullName
        if ($file.EndsWith('.zip')) {
            $unpack = Join-Path $stage 'verify'
            Expand-Archive -LiteralPath $file -DestinationPath $unpack
            if ((Get-FileHash (Join-Path $unpack 'rustphp.exe')).Hash -ne (Get-FileHash $exe).Hash) {
                throw 'Portable archive did not include the signed executable'
            }
        } else {
            Set-ReleaseSignature $file
        }
        Move-Item -LiteralPath $file -Destination $packages
    }
    [IO.Directory]::Move($packages, $destination)
} finally {
    $env:CARGO_TARGET_DIR = $previousTarget
    Pop-Location
    if ($stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
}
