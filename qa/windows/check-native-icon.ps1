# Inspect the real Windows PE icon resources without launching rustphp.exe.
# Run in the acceptance-pack directory on Windows:
#   powershell -ExecutionPolicy Bypass -File .\check-native-icon.ps1
param([string]$Exe = (Join-Path $PSScriptRoot 'rustphp.exe'))
$ErrorActionPreference = 'Stop'
if (-not (Test-Path -LiteralPath $Exe -PathType Leaf)) { throw "Missing Windows executable: $Exe" }

Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class RustPhpIconResources {
    private delegate bool ResourceNameCallback(IntPtr module, IntPtr type, IntPtr name, IntPtr context);
    [DllImport("kernel32.dll", EntryPoint="LoadLibraryExW", CharSet=CharSet.Unicode, SetLastError=true)]
    private static extern IntPtr LoadLibraryEx(string path, IntPtr file, uint flags);
    [DllImport("kernel32.dll", EntryPoint="EnumResourceNamesW", SetLastError=true)]
    private static extern bool EnumResourceNames(IntPtr module, IntPtr type, ResourceNameCallback callback, IntPtr context);
    [DllImport("kernel32.dll", SetLastError=true)]
    private static extern bool FreeLibrary(IntPtr module);
    [DllImport("shell32.dll", EntryPoint="ExtractIconExW", CharSet=CharSet.Unicode)]
    private static extern uint ExtractIconEx(string path, int index, out IntPtr large, out IntPtr small, uint count);
    [DllImport("user32.dll")]
    private static extern bool DestroyIcon(IntPtr icon);
    public static bool HasResource(string path, int type) {
        IntPtr module = LoadLibraryEx(path, IntPtr.Zero, 0x2); // LOAD_LIBRARY_AS_DATAFILE: no code runs
        if (module == IntPtr.Zero) throw new System.ComponentModel.Win32Exception(Marshal.GetLastWin32Error());
        try {
            bool found = false;
            ResourceNameCallback callback = (m, t, n, c) => { found = true; return true; };
            EnumResourceNames(module, new IntPtr(type), callback, IntPtr.Zero);
            GC.KeepAlive(callback);
            return found;
        } finally { FreeLibrary(module); }
    }
    public static uint CountIcons(string path) {
        IntPtr large, small;
        uint count = ExtractIconEx(path, -1, out large, out small, 0);
        return count;
    }
    public static bool CanExtract(string path) {
        IntPtr large, small;
        uint count = ExtractIconEx(path, 0, out large, out small, 1);
        try { return count > 0 && large != IntPtr.Zero && small != IntPtr.Zero; }
        finally {
            if (large != IntPtr.Zero) DestroyIcon(large);
            if (small != IntPtr.Zero) DestroyIcon(small);
        }
    }
}
'@
$path = (Resolve-Path -LiteralPath $Exe).Path
$checks = [ordered]@{
    'RT_ICON (image data)' = [RustPhpIconResources]::HasResource($path, 3)
    'RT_GROUP_ICON (Windows application icon)' = [RustPhpIconResources]::HasResource($path, 14)
    'Explorer can extract large and small icons' = [RustPhpIconResources]::CanExtract($path)
}
foreach ($item in $checks.GetEnumerator()) {
    $status = if ($item.Value) { 'PASS' } else { 'FAIL' }
    Write-Host "$status  $($item.Key)"
}
Write-Host "Icon groups extractable: $([RustPhpIconResources]::CountIcons($path))"
Write-Host "Inspect the executable in Explorer (large and small icon views) for the RustPHP logo."
if ($checks.Values -contains $false) { exit 1 }
