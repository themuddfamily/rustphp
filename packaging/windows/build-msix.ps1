<#
.SYNOPSIS
    Builds RustPHP MSIX packages (Microsoft Store / sideloading) on Windows with makeappx.exe
    from the Windows 10/11 SDK, optionally an .msixbundle of several architectures.

.DESCRIPTION
    powershell -ExecutionPolicy Bypass -File packaging\windows\build-msix.ps1 -Target x86_64-pc-windows-msvc -NoBuild

    The package identity comes from packaging\windows\msix\identity.env (placeholders until
    the Partner Center account exists), overridable with the RUSTPHP_MSIX_IDENTITY_NAME,
    RUSTPHP_MSIX_PUBLISHER, RUSTPHP_MSIX_PUBLISHER_DISPLAY_NAME and RUSTPHP_MSIX_DISPLAY_NAME
    environment variables. Store submissions are uploaded unsigned: the Store signs them.
    -TestSign signs a copy with a throw-away self-signed certificate (subject = Publisher)
    for local sideloading and exports it as rustphp-msix-test.cer.

    Outputs in <target dir>\msix (CARGO_TARGET_DIR is honoured):
        rustphp-<version>-windows-<arch>.msix
        rustphp-<version>-windows.msixbundle            (-Bundle)
        rustphp-<version>-windows-<arch>-test-signed.msix, rustphp-msix-test.cer   (-TestSign)

.PARAMETER Target
    One or more Rust target triples (x86_64-pc-windows-msvc, aarch64-pc-windows-msvc).
    Without -Target, -Bundle bundles the .msix files already in the output directory
    (release.yml builds each architecture on its own runner, then bundles them).
.PARAMETER NoBuild
    Package the existing release binaries instead of running cargo build.
.PARAMETER Bundle
    Also write an .msixbundle of every package in the output directory for this version.
.PARAMETER TestSign
    Also write test-signed copies (signtool.exe from the same SDK).
.PARAMETER OutDir
    Output directory (default: <target dir>\msix).
#>
[CmdletBinding()]
param(
    [string[]]$Target = @(),
    [string]$OutDir = "",
    [switch]$NoBuild,
    [switch]$Bundle,
    [switch]$TestSign
)
$ErrorActionPreference = "Stop"
if (-not $Target.Count -and -not $Bundle) { throw "Pass -Target (and/or -Bundle to bundle the .msix files already in -OutDir)" }
$Root = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
. (Join-Path $PSScriptRoot "notices.ps1")
$Msix = Join-Path $PSScriptRoot "msix"
$TargetDir = if ($env:CARGO_TARGET_DIR) { [IO.Path]::GetFullPath($env:CARGO_TARGET_DIR) } else { Join-Path $Root "target" }
if (-not $OutDir) { $OutDir = Join-Path $TargetDir "msix" }
New-Item -ItemType Directory -Force $OutDir | Out-Null

# Workspace version, prerelease/build suffix dropped, four parts with the last one 0.
$inWorkspace = $false; $Version = $null
foreach ($l in Get-Content (Join-Path $Root "Cargo.toml")) {
    if ($l -match '^\[workspace\.package\]') { $inWorkspace = $true; continue }
    if ($l -match '^\[') { $inWorkspace = $false }
    if ($inWorkspace -and $l -match '^version = "([^"]+)"') { $Version = $Matches[1]; break }
}
if (-not $Version) { throw "No [workspace.package] version in Cargo.toml" }
$parts = @((($Version -split '[-+]')[0] -split '\.') + @('0', '0', '0'))[0..2]
# The Store does not accept a package version whose first part is 0, so the package
# major is the Cargo major + 1 (0.1.0 -> 1.1.0.0, 1.0.0 -> 2.0.0.0): always increasing.
$parts[0] = [string]([int]$parts[0] + 1)
$MsixVersion = "$($parts -join '.').0"

$Identity = @{}
foreach ($l in Get-Content (Join-Path $Msix "identity.env")) {
    if ($l -match '^\s*#' -or $l -notmatch '=') { continue }
    $k, $v = $l -split '=', 2
    $Identity[$k.Trim()] = $v
}
foreach ($k in 'IDENTITY_NAME', 'PUBLISHER', 'PUBLISHER_DISPLAY_NAME', 'DISPLAY_NAME') {
    $override = [Environment]::GetEnvironmentVariable("RUSTPHP_MSIX_$k")
    if ($override) { $Identity[$k] = $override }
    if (-not $Identity[$k]) { throw "$k is empty" }
}
if (-not $Identity['PUBLISHER'].StartsWith('CN=')) { throw "PUBLISHER must start with CN=" }

function Find-SdkTool($name) {
    $cmd = Get-Command $name -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    $hostArch = if ($env:PROCESSOR_ARCHITECTURE -eq 'ARM64') { 'arm64' } else { 'x64' }
    $kits = Join-Path ${env:ProgramFiles(x86)} "Windows Kits\10\bin"
    $found = Get-ChildItem $kits -Directory -ErrorAction SilentlyContinue | Where-Object Name -match '^10\.' |
        Sort-Object { [version]$_.Name } -Descending |
        ForEach-Object { Join-Path $_.FullName "$hostArch\$name" } | Where-Object { Test-Path $_ } | Select-Object -First 1
    if (-not $found) { throw "$name not found: install the Windows 10/11 SDK (App Certification Kit / MSIX tools)" }
    return $found
}
$MakeAppx = Find-SdkTool "makeappx.exe"
function Xml($s) { return [Security.SecurityElement]::Escape($s) }

$Packages = @()
Push-Location $Root
try {
    foreach ($t in $Target) {
        $Arch = switch ($t) { "x86_64-pc-windows-msvc" { "x64" } "aarch64-pc-windows-msvc" { "arm64" } default { throw "Unsupported MSIX target $t" } }
        if (-not $NoBuild) {
            & cargo build --locked --release -p rustphp --target $t --features native-web-preview
            if ($LASTEXITCODE) { throw "Cargo failed" }
        }
        $Exe = Join-Path $TargetDir "$t\release\rustphp.exe"
        if (-not (Test-Path $Exe)) { throw "$Exe not found" }
        $Stage = Join-Path $OutDir "stage-$Arch"
        if (Test-Path $Stage) { Remove-Item -Recurse -Force $Stage }
        New-Item -ItemType Directory -Force (Join-Path $Stage "Assets") | Out-Null
        Copy-Item $Exe (Join-Path $Stage "rustphp.exe")
        Write-PackagedNotices -Root $Root -Out (Join-Path $Stage "THIRD-PARTY-NOTICES.txt") | Out-Null
        # Fallback install-kind marker; package identity (GetCurrentPackageFullName) wins.
        Set-Content -LiteralPath (Join-Path $Stage "rustphp-install.kind") -Value 'msix' -Encoding Ascii
        Copy-Item (Join-Path $Msix "Assets\*.png") (Join-Path $Stage "Assets")
        $Manifest = (Get-Content -Raw (Join-Path $Msix "AppxManifest.xml.in")).
            Replace('@IDENTITY_NAME@', (Xml $Identity['IDENTITY_NAME'])).
            Replace('@PUBLISHER_DISPLAY_NAME@', (Xml $Identity['PUBLISHER_DISPLAY_NAME'])).
            Replace('@PUBLISHER@', (Xml $Identity['PUBLISHER'])).
            Replace('@DISPLAY_NAME@', (Xml $Identity['DISPLAY_NAME'])).
            Replace('@VERSION@', $MsixVersion).Replace('@ARCH@', $Arch)
        if ($Manifest -match '@[A-Z_]+@') { throw "Unsubstituted placeholder in AppxManifest.xml" }
        [IO.File]::WriteAllText((Join-Path $Stage "AppxManifest.xml"), $Manifest, (New-Object Text.UTF8Encoding $false))
        $Package = Join-Path $OutDir "rustphp-$Version-windows-$Arch.msix"
        & $MakeAppx pack /o /h SHA256 /d $Stage /p $Package
        if ($LASTEXITCODE) { throw "makeappx pack failed" }
        $Packages += $Package
    }
} finally { Pop-Location }

if ($Bundle) {
    $BundleInput = Join-Path $OutDir "bundle-input"
    if (Test-Path $BundleInput) { Remove-Item -Recurse -Force $BundleInput }
    New-Item -ItemType Directory -Force $BundleInput | Out-Null
    Get-ChildItem $OutDir -Filter "rustphp-$Version-windows-*.msix" | Where-Object Name -notmatch 'test-signed' |
        ForEach-Object { Copy-Item $_.FullName $BundleInput }
    $BundlePath = Join-Path $OutDir "rustphp-$Version-windows.msixbundle"
    & $MakeAppx bundle /o /bv $MsixVersion /d $BundleInput /p $BundlePath
    if ($LASTEXITCODE) { throw "makeappx bundle failed" }
    Remove-Item -Recurse -Force $BundleInput
}

if ($TestSign) {
    $SignTool = Find-SdkTool "signtool.exe"
    # Throw-away certificate in the user's store only for the time of signing.
    $cert = New-SelfSignedCertificate -Type Custom -Subject $Identity['PUBLISHER'] -KeyUsage DigitalSignature `
        -FriendlyName "RustPHP MSIX test signing" -CertStoreLocation "Cert:\CurrentUser\My" `
        -TextExtension @("2.5.29.37={text}1.3.6.1.5.5.7.3.3", "2.5.29.19={text}") -NotAfter (Get-Date).AddDays(30)
    try {
        Export-Certificate -Cert $cert -FilePath (Join-Path $OutDir "rustphp-msix-test.cer") | Out-Null
        foreach ($p in $Packages) {
            $Signed = $p -replace '\.msix$', '-test-signed.msix'
            Copy-Item $p $Signed -Force
            & $SignTool sign /fd SHA256 /sha1 $cert.Thumbprint /s My $Signed
            if ($LASTEXITCODE) { throw "signtool failed" }
        }
    } finally { Remove-Item -LiteralPath "Cert:\CurrentUser\My\$($cert.Thumbprint)" -ErrorAction SilentlyContinue }
}
Get-ChildItem $OutDir -File | Where-Object Extension -in '.msix', '.msixbundle', '.cer' | ForEach-Object { Write-Host "built $($_.FullName)" }
