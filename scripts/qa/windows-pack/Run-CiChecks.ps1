# RustPHP Windows packaging and preview acceptance for a throw-away Windows machine
# (a windows-2025 GitHub runner: .github/workflows/accept-windows-pack.yml).
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File Run-CiChecks.ps1 -Pack <dir> -Out <dir> [-Php C:\tools\php\php.exe]
#
# -Pack holds what the release recipe built plus the acceptance helpers:
#   rustphp-*-portable.zip, rustphp-*-setup.exe (Inno Setup), rustphp-*.msi,
#   rustphp-*-test-signed.msix + rustphp-msix-test.cer, rustphp.wxs,
#   THIRD-PARTY-NOTICES.txt, rustphp.ico, pack-info.txt and windows_*_acceptance.exe.
# The qa/windows scripts are taken from this checkout (so a script fix needs no rebuild).
#
# Unlike the hand-run packs this script DOES change the machine: it installs and removes the
# Inno Setup, MSI and MSIX packages with file associations, the PATH entry and the context
# menu for the current user. Run it only on a disposable machine.
# Writes ci-results.md / ci-results.json, the sub-scripts' summaries and PNG evidence
# (Explorer icons, desktop screenshots) into -Out. Exit code 1 when a check failed.
param(
    [Parameter(Mandatory = $true)][string]$Pack,
    [Parameter(Mandatory = $true)][string]$Out,
    [string]$Php = '',
    # x64 folder of a Mesa build (opengl32.dll, libgallium_wgl.dll): copied beside the unpacked
    # portable rustphp.exe on machines without an OpenGL 2 driver (GPU-less runners).
    [string]$MesaDir = ''
)
$ErrorActionPreference = 'Continue'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$repo = (Resolve-Path (Join-Path $here '..\..\..')).Path
$Pack = (Resolve-Path $Pack).Path
New-Item -ItemType Directory -Force $Out | Out-Null
$Out = (Resolve-Path $Out).Path
$results = New-Object System.Collections.Generic.List[object]
$work = Join-Path ([IO.Path]::GetTempPath()) ('rustphp-ci-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
New-Item -ItemType Directory -Force $work | Out-Null

function Add-Result([string]$id, [string]$items, [bool]$ok, [string]$detail, [switch]$Skip) {
    $status = if ($Skip) { 'skip' } elseif ($ok) { 'pass' } else { 'fail' }
    $results.Add([pscustomobject][ordered]@{ id = $id; roadmap = $items; status = $status; detail = $detail })
    Write-Host ("{0,-5} {1}: {2}" -f $status.ToUpper(), $id, $detail)
}
function Quote-Arg([string]$a) {
    if ($a -and $a -notmatch '[\s"]') { return $a }
    return '"' + ($a -replace '(\\*)"', '$1$1\"' -replace '(\\+)$', '$1$1') + '"'
}
function Run-Exe([string]$exe, [string[]]$arguments, [int]$timeoutSeconds = 300, [hashtable]$Environment = @{}, [switch]$NoWait) {
    $start = New-Object Diagnostics.ProcessStartInfo
    $start.FileName = $exe
    $start.Arguments = (($arguments | ForEach-Object { Quote-Arg $_ }) -join ' ')
    $start.WorkingDirectory = $work
    $start.UseShellExecute = $false
    foreach ($k in $Environment.Keys) { $start.EnvironmentVariables[$k] = "$($Environment[$k])" }
    if ($NoWait) { return [Diagnostics.Process]::Start($start) }
    $start.CreateNoWindow = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $p = [Diagnostics.Process]::Start($start)
    $o = $p.StandardOutput.ReadToEndAsync(); $e = $p.StandardError.ReadToEndAsync()
    if (-not $p.WaitForExit($timeoutSeconds * 1000)) { try { $p.Kill() } catch {}; return [pscustomobject]@{ Code = -1; Out = ''; Err = "timed out after $timeoutSeconds s" } }
    $p.WaitForExit()
    return [pscustomobject]@{ Code = $p.ExitCode; Out = $o.Result; Err = $e.Result }
}
function One-Line([string]$text) { return (($text.Trim() -replace '\|', '/') -replace '\s*\r?\n\s*', ' ; ') }
function Pack-File([string]$filter) {
    return Get-ChildItem $Pack -Filter $filter -File -ErrorAction SilentlyContinue | Sort-Object Name | Select-Object -First 1
}
# Runs one of the qa/windows scripts from a private folder holding the files it expects.
function Run-SubScript([string]$id, [string]$items, [string]$dir, [string]$script, [string[]]$arguments, [string]$summaryName) {
    Write-Host ''
    Write-Host "== $script $($arguments -join ' ')"
    Copy-Item (Join-Path $repo "qa\windows\$script") $dir -Force
    & powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $dir $script) @arguments | Out-Host
    $code = $LASTEXITCODE
    Get-ChildItem $dir -File | Where-Object { $_.Name -match '(summary\.txt|report\.json|stderr\.txt)$' } | Copy-Item -Destination $Out -Force
    $summary = Join-Path $dir $summaryName
    if (-not (Test-Path $summary)) { Add-Result $id $items $false "$script wrote no $summaryName (exit $code)"; return }
    $lines = Get-Content $summary
    $pass = @($lines | Where-Object { $_ -match '^PASS' }).Count
    $fail = @($lines | Where-Object { $_ -match '^FAIL' })
    $skip = @($lines | Where-Object { $_ -match '^SKIP' })
    $detail = "$pass passed, $($fail.Count) failed, $($skip.Count) skipped (see $summaryName)"
    if ($fail.Count) { $detail += ': ' + (($fail | Select-Object -First 6) -join ' ; ') }
    elseif ($skip.Count) { $detail += '; skipped: ' + (($skip | Select-Object -First 6 | ForEach-Object { $_.Substring(0, [Math]::Min(110, $_.Length)) }) -join ' ; ') }
    Add-Result $id $items ($fail.Count -eq 0 -and $pass -gt 0) (One-Line $detail)
}

Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms
Add-Type -ReferencedAssemblies System.Drawing -TypeDefinition @'
using System;
using System.Drawing;
using System.Runtime.InteropServices;
using System.Text;
public static class RustPhpShell {
    [StructLayout(LayoutKind.Sequential)] public struct SIZE { public int cx; public int cy; }
    [ComImport, Guid("bcc18b79-ba16-442f-80c4-8a59c30c463b"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IShellItemImageFactory { [PreserveSig] int GetImage(SIZE size, int flags, out IntPtr bitmap); }
    [DllImport("shell32.dll", CharSet = CharSet.Unicode, PreserveSig = false)]
    private static extern void SHCreateItemFromParsingName(string path, IntPtr bindContext, [In] ref Guid iid, [MarshalAs(UnmanagedType.Interface)] out IShellItemImageFactory item);
    [DllImport("gdi32.dll")] private static extern bool DeleteObject(IntPtr handle);
    [DllImport("gdi32.dll")] private static extern bool DeleteDC(IntPtr dc);
    [DllImport("gdi32.dll")] private static extern IntPtr CreateCompatibleDC(IntPtr dc);
    [DllImport("gdi32.dll")] private static extern int GetObject(IntPtr handle, int size, ref BITMAP bitmap);
    [DllImport("gdi32.dll")] private static extern int GetDIBits(IntPtr dc, IntPtr bitmap, uint start, uint lines, [Out] byte[] bits, ref BITMAPINFOHEADER info, uint usage);
    [StructLayout(LayoutKind.Sequential)] private struct BITMAP { public int type, width, height, widthBytes; public ushort planes, bitsPixel; public IntPtr bits; }
    [StructLayout(LayoutKind.Sequential)] private struct BITMAPINFOHEADER {
        public uint size; public int width, height; public ushort planes, bitCount; public uint compression, sizeImage;
        public int xPelsPerMeter, yPelsPerMeter; public uint clrUsed, clrImportant;
    }
    // The image Explorer shows for the item at this size. SIIGBF_ICONONLY (4): the icon, not a
    // thumbnail; SIIGBF_BIGGERSIZEOK is not set, so the shell scales as Explorer does.
    public static Bitmap ShellImage(string path, int size) {
        Guid iid = new Guid("bcc18b79-ba16-442f-80c4-8a59c30c463b");
        IShellItemImageFactory factory;
        SHCreateItemFromParsingName(path, IntPtr.Zero, ref iid, out factory);
        IntPtr handle;
        SIZE s; s.cx = size; s.cy = size;
        int hr = factory.GetImage(s, 4, out handle);
        if (hr != 0) Marshal.ThrowExceptionForHR(hr);
        IntPtr dc = CreateCompatibleDC(IntPtr.Zero);
        try {
            BITMAP info = new BITMAP();
            GetObject(handle, Marshal.SizeOf(typeof(BITMAP)), ref info);
            // Top-down 32-bit premultiplied BGRA, whatever the section's own row order.
            BITMAPINFOHEADER header = new BITMAPINFOHEADER();
            header.size = 40; header.width = info.width; header.height = -info.height; header.planes = 1; header.bitCount = 32;
            byte[] bits = new byte[info.width * info.height * 4];
            if (GetDIBits(dc, handle, 0, (uint)info.height, bits, ref header, 0) == 0) throw new InvalidOperationException("GetDIBits failed");
            bool alpha = false;
            for (int i = 3; i < bits.Length; i += 4) if (bits[i] != 0) { alpha = true; break; }
            if (!alpha) for (int i = 3; i < bits.Length; i += 4) bits[i] = 255;
            Bitmap result = new Bitmap(info.width, info.height, System.Drawing.Imaging.PixelFormat.Format32bppPArgb);
            var data = result.LockBits(new Rectangle(0, 0, info.width, info.height), System.Drawing.Imaging.ImageLockMode.WriteOnly, System.Drawing.Imaging.PixelFormat.Format32bppPArgb);
            for (int y = 0; y < info.height; y++) Marshal.Copy(bits, y * info.width * 4, new IntPtr(data.Scan0.ToInt64() + (long)y * data.Stride), info.width * 4);
            result.UnlockBits(data);
            return result;
        } finally { DeleteDC(dc); DeleteObject(handle); }
    }
    // Mean absolute difference per channel (0..255) of two images composited on white,
    // compared at the first image's size.
    public static double Difference(Bitmap a, Bitmap b) {
        using (Bitmap fa = Flatten(a, a.Width, a.Height)) using (Bitmap fb = Flatten(b, a.Width, a.Height)) {
            long sum = 0;
            for (int y = 0; y < fa.Height; y++) for (int x = 0; x < fa.Width; x++) {
                Color p = fa.GetPixel(x, y), q = fb.GetPixel(x, y);
                sum += Math.Abs(p.R - q.R) + Math.Abs(p.G - q.G) + Math.Abs(p.B - q.B);
            }
            return sum / (3.0 * fa.Width * fa.Height);
        }
    }
    // Share of pixels that are not (nearly) white after compositing on white: a blank or
    // generic white document icon scores close to 0.
    public static double Coverage(Bitmap a) {
        using (Bitmap f = Flatten(a, a.Width, a.Height)) {
            int n = 0;
            for (int y = 0; y < f.Height; y++) for (int x = 0; x < f.Width; x++) { Color p = f.GetPixel(x, y); if (p.R < 235 || p.G < 235 || p.B < 235) n++; }
            return n / (double)(f.Width * f.Height);
        }
    }
    private static Bitmap Flatten(Bitmap source, int w, int h) {
        Bitmap result = new Bitmap(w, h, System.Drawing.Imaging.PixelFormat.Format24bppRgb);
        using (Graphics g = Graphics.FromImage(result)) {
            g.Clear(Color.White);
            g.InterpolationMode = System.Drawing.Drawing2D.InterpolationMode.HighQualityBicubic;
            g.DrawImage(source, 0, 0, w, h);
        }
        return result;
    }
    [ComImport, Guid("F04061AC-1659-4a3f-A954-775AA57FC083"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IAssocHandler {
        [PreserveSig] int GetName([MarshalAs(UnmanagedType.LPWStr)] out string name);
        [PreserveSig] int GetUIName([MarshalAs(UnmanagedType.LPWStr)] out string name);
    }
    [ComImport, Guid("973810ae-9599-4b88-9e4d-6ee98c9552da"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IEnumAssocHandlers { [PreserveSig] int Next(int count, [MarshalAs(UnmanagedType.Interface)] out IAssocHandler handler, out int fetched); }
    [DllImport("shell32.dll", CharSet = CharSet.Unicode, PreserveSig = false)]
    private static extern void SHAssocEnumHandlers(string extension, int filter, [MarshalAs(UnmanagedType.Interface)] out IEnumAssocHandlers handlers);
    // The applications Explorer lists under "Open with" for an extension: "UI name|program".
    public static string[] OpenWith(string extension) {
        var list = new System.Collections.Generic.List<string>();
        IEnumAssocHandlers handlers;
        SHAssocEnumHandlers(extension, 0, out handlers);
        IAssocHandler handler; int fetched;
        while (handlers.Next(1, out handler, out fetched) == 0 && fetched == 1) {
            string name, ui; handler.GetName(out name); handler.GetUIName(out ui);
            list.Add(ui + "|" + name);
        }
        return list.ToArray();
    }
    [DllImport("shell32.dll")] private static extern void SHChangeNotify(int eventId, int flags, IntPtr a, IntPtr b);
    public static void AssociationsChanged() { SHChangeNotify(0x08000000, 0, IntPtr.Zero, IntPtr.Zero); }
}
'@

function Save-Desktop([string]$name) {
    try {
        $b = [System.Windows.Forms.SystemInformation]::VirtualScreen
        $bmp = New-Object System.Drawing.Bitmap($b.Width, $b.Height)
        $g = [System.Drawing.Graphics]::FromImage($bmp)
        $g.CopyFromScreen($b.Left, $b.Top, 0, 0, $bmp.Size)
        $g.Dispose()
        $path = Join-Path $Out $name
        $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
        $bmp.Dispose()
        return $path
    } catch { Write-Host "desktop capture failed: $_"; return $null }
}
# The frame of an .ico nearest to a size, as a bitmap (System.Drawing's Icon.ToBitmap
# mangles PNG-compressed frames).
function Ico-Frame([string]$path, [int]$size) {
    $bytes = [IO.File]::ReadAllBytes($path)
    $count = [BitConverter]::ToUInt16($bytes, 4)
    $best = $null
    for ($i = 0; $i -lt $count; $i++) {
        $o = 6 + 16 * $i
        $w = if ($bytes[$o] -eq 0) { 256 } else { [int]$bytes[$o] }
        $entry = @{ Width = $w; Length = [BitConverter]::ToInt32($bytes, $o + 8); Offset = [BitConverter]::ToInt32($bytes, $o + 12); Bits = [BitConverter]::ToUInt16($bytes, $o + 6) }
        if (-not $best -or [Math]::Abs($w - $size) -lt [Math]::Abs($best.Width - $size) -or ($w -eq $best.Width -and $entry.Bits -gt $best.Bits)) { $best = $entry }
    }
    $data = New-Object byte[] $best.Length
    [Array]::Copy($bytes, $best.Offset, $data, 0, $best.Length)
    if ($data[0] -eq 0x89 -and $data[1] -eq 0x50) {
        return New-Object System.Drawing.Bitmap((New-Object IO.MemoryStream(, $data)))
    }
    # A single-frame .ico around the DIB frame.
    $single = New-Object IO.MemoryStream
    $single.Write($bytes, 0, 4); $single.Write([BitConverter]::GetBytes([uint16]1), 0, 2)
    $o = 6 + 16 * [Array]::IndexOf(@(0..($count - 1) | ForEach-Object { [BitConverter]::ToInt32($bytes, 6 + 16 * $_ + 12) }), $best.Offset)
    $single.Write($bytes, $o, 12); $single.Write([BitConverter]::GetBytes([int]22), 0, 4); $single.Write($data, 0, $data.Length)
    $single.Position = 0
    $icon = New-Object System.Drawing.Icon($single, $best.Width, $best.Width)
    return $icon.ToBitmap()
}
function Same-PathList([string]$a, [string]$b) {
    $x = @("$a" -split ';' | Where-Object { $_ } | ForEach-Object { $_.TrimEnd('\') })
    $y = @("$b" -split ';' | Where-Object { $_ } | ForEach-Object { $_.TrimEnd('\') })
    return (($x -join ';') -ieq ($y -join ';'))
}
function User-Path { return [Environment]::GetEnvironmentVariable('Path', 'User') }
function Reg-Default([string]$sub) {
    $k = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey($sub)
    if (-not $k) { return $null }
    try { return "$($k.GetValue(''))" } finally { $k.Close() }
}
function Reg-HasValue([string]$sub, [string]$name) {
    $k = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey($sub)
    if (-not $k) { return $false }
    try { return ($k.GetValueNames() -contains $name) } finally { $k.Close() }
}
# Everything RustPHP's installers may register for the current user.
function RustPhp-Registry {
    $found = New-Object System.Collections.Generic.List[string]
    foreach ($sub in 'Software\Classes\RustPHP.php', 'Software\Classes\RustPHP.phtml', 'Software\Classes\RustPHP.twig', 'Software\Classes\RustPHP.json',
        'Software\Classes\Applications\rustphp.exe', 'Software\RustPHP', 'Software\Classes\Directory\shell\RustPHP',
        'Software\Classes\Directory\Background\shell\RustPHP', 'Software\Classes\*\shell\RustPHP.Edit',
        'Software\Microsoft\Windows\CurrentVersion\App Paths\rustphp.exe') {
        $k = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey($sub)
        if ($k) { $k.Close(); $found.Add($sub) }
    }
    foreach ($ext in '.php', '.phtml', '.twig', '.json') {
        if (Reg-HasValue "Software\Classes\$ext\OpenWithProgids" "RustPHP$ext") { $found.Add("$ext OpenWithProgids") }
    }
    if (Reg-HasValue 'Software\RegisteredApplications' 'RustPHP') { $found.Add('RegisteredApplications') }
    return , $found.ToArray()
}

Write-Host "RustPHP Windows packaging acceptance  $(Get-Date -Format s)  ($([Environment]::OSVersion.VersionString))"
$os = Get-CimInstance Win32_OperatingSystem -ErrorAction SilentlyContinue
$packInfo = Join-Path $Pack 'pack-info.txt'
if (Test-Path $packInfo) { Get-Content $packInfo | ForEach-Object { Write-Host "pack: $_" } }
$screen = [System.Windows.Forms.SystemInformation]::VirtualScreen
Write-Host "desktop: $($screen.Width)x$($screen.Height), session $([Diagnostics.Process]::GetCurrentProcess().SessionId), interactive $([Environment]::UserInteractive)"

# --- 0. artifacts of the release recipe -----------------------------------------------
$zip = Pack-File 'rustphp-*-portable.zip'
$setup = Pack-File 'rustphp-*-setup.exe'
$msi = Pack-File 'rustphp-*.msi'
$msix = Pack-File 'rustphp-*-test-signed.msix'
$storeMsix = Get-ChildItem $Pack -Filter 'rustphp-*.msix' -File | Where-Object { $_.Name -notmatch 'test-signed' } | Select-Object -First 1
$have = @($zip, $setup, $msi, $msix, $storeMsix | Where-Object { $_ } | ForEach-Object { "$($_.Name) ($([Math]::Round($_.Length / 1MB, 1)) MB)" })
Add-Result 'release-artifacts' '808' ([bool]($zip -and $setup -and $msi -and $msix -and $storeMsix)) ("built by packaging\windows\build.ps1, build-msi.ps1, build-msix.ps1 -TestSign: " + ($have -join ', '))

# --- 1. portable zip: identity, icon as Explorer shows it -----------------------------
$portable = Join-Path $work 'portable'
$app = Join-Path $portable 'rustphp.exe'
if ($zip) {
    Expand-Archive -LiteralPath $zip.FullName -DestinationPath $portable
    $names = @(Get-ChildItem $portable -File | ForEach-Object Name | Sort-Object)
    $expected = @('README.txt', 'THIRD-PARTY-NOTICES.txt', 'pstorm.cmd', 'rustphp-portable.cmd', 'rustphp.exe')
    Add-Result 'portable-contents' '808, 809' (-not (Compare-Object $names $expected)) "portable zip holds: $($names -join ', ')"
    if ($MesaDir) {
        foreach ($dll in 'opengl32.dll', 'libgallium_wgl.dll', 'libglapi.dll') { Copy-Item (Join-Path $MesaDir $dll) $portable -ErrorAction SilentlyContinue }
        Write-Host "software OpenGL beside the unpacked rustphp.exe: $(@(Get-ChildItem $portable -Filter '*.dll' | ForEach-Object Name) -join ', ')"
    }

    $iconOut = & powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $repo 'qa\windows\check-native-icon.ps1') -Exe $app 2>&1 | Out-String
    Add-Result 'native-icon-resources' '93' ($LASTEXITCODE -eq 0) ("check-native-icon.ps1 on the packed rustphp.exe: " + (One-Line $iconOut))

    # The committed artwork at each size, and what the shell (Explorer) renders for the file.
    $ico = Join-Path $repo 'packaging\windows\rustphp.ico'
    $worst = 0.0; $rows = @()
    foreach ($size in 256, 48, 32, 16) {
        try {
            $shell = [RustPhpShell]::ShellImage($app, $size)
            $shell.Save((Join-Path $Out "explorer-icon-rustphp-exe-$size.png"), [System.Drawing.Imaging.ImageFormat]::Png)
            $ref = Ico-Frame $ico $size
            $ref.Save((Join-Path $Out "reference-ico-$size.png"), [System.Drawing.Imaging.ImageFormat]::Png)
            $diff = [RustPhpShell]::Difference($shell, $ref)
            $cover = [RustPhpShell]::Coverage($shell)
            $rows += ("{0}px {1}x{2} diff {3:N1} ink {4:P0}" -f $size, $shell.Width, $shell.Height, $diff, $cover)
            if ($diff -gt $worst) { $worst = $diff }
            if ($cover -lt 0.15) { $worst = 255 }
            $shell.Dispose(); $ref.Dispose()
        } catch { $rows += "${size}px: $_"; $worst = 255 }
    }
    try {
        $assoc = [System.Drawing.Icon]::ExtractAssociatedIcon($app)
        $assoc.ToBitmap().Save((Join-Path $Out 'explorer-icon-rustphp-exe-associated.png'), [System.Drawing.Imaging.ImageFormat]::Png)
    } catch { $rows += "ExtractAssociatedIcon: $_" }
    Add-Result 'explorer-icon-artwork' '93' ($worst -lt 25) ("shell image of rustphp.exe against packaging\windows\rustphp.ico (mean channel difference, 0-255; limit 25; edge antialiasing differs at small sizes): " + ($rows -join '; ') + '; PNGs saved for visual inspection')

    $v = Run-Exe $app @('--verbose', '--version') 120
    $text = ($v.Out + $v.Err)
    Add-Result 'portable-version' '93, 808' ($v.Code -eq 0 -and $text -match 'RustPHP' -and $text -notmatch 'RustPy|PyCharm') ("rustphp --verbose --version (exit $($v.Code)): " + (One-Line $text))
    $shim = Run-Exe $env:ComSpec @('/d', '/c', (Join-Path $portable 'pstorm.cmd'), '--verbose', '--version', '>', (Join-Path $work 'shim.txt'), '2>&1') 120
    $shimText = if (Test-Path (Join-Path $work 'shim.txt')) { Get-Content -Raw (Join-Path $work 'shim.txt') } else { '' }
    Add-Result 'portable-pstorm-shim' '93, 809' ($shim.Code -eq 0 -and "$shimText" -match 'RustPHP \d') ("pstorm.cmd --verbose --version > file (exit $($shim.Code)): " + (One-Line "$shimText"))
    # A release rustphp.exe is a GUI-subsystem program: what a script gets back from it through
    # cmd.exe, a batch shim, a file redirection and PowerShell.
    $probe = @()
    $cases = [ordered]@{
        'cmd /c rustphp --version (pipe)' = "`"$app`" --version"
        'cmd /c pstorm --version (pipe)' = "`"$(Join-Path $portable 'pstorm.cmd')`" --version"
        'cmd /c rustphp --version > file' = "`"$app`" --version > `"$work\v3.txt`" 2>&1"
        'cmd /c pstorm --version > file' = "`"$(Join-Path $portable 'pstorm.cmd')`" --version > `"$work\v4.txt`" 2>&1"
        'cmd /c start /wait /b rustphp --version (pipe)' = "start `"`" /wait /b `"$app`" --version"
    }
    $n = 0; $silent = @()
    foreach ($name in $cases.Keys) {
        $n++
        $start = New-Object Diagnostics.ProcessStartInfo
        $start.FileName = $env:ComSpec; $start.Arguments = '/d /s /c "' + $cases[$name] + '"'; $start.UseShellExecute = $false; $start.CreateNoWindow = $true
        $start.RedirectStandardOutput = $true; $start.RedirectStandardError = $true; $start.WorkingDirectory = $work
        $p = [Diagnostics.Process]::Start($start)
        $o = $p.StandardOutput.ReadToEndAsync(); $e = $p.StandardError.ReadToEndAsync()
        if (-not $p.WaitForExit(120000)) { try { $p.Kill() } catch {} }
        Start-Sleep -Milliseconds 1500
        $got = if ($o.Wait(5000)) { $o.Result } else { '<pipe still open>' }
        $file = Join-Path $work "v$n.txt"
        if ($name -match '> file') { $got = if (Test-Path $file) { Get-Content -Raw $file } else { '<no file>' } }
        $okCase = "$got" -match 'RustPHP \d'
        if (-not $okCase) { $silent += $name }
        $probe += "$name -> exit $($p.ExitCode), $(if ($okCase) { 'prints the version' } else { "no version text ('$(One-Line "$got")')" })"
    }
    $ps = (& $app --version 2>&1 | Out-String)
    $probe += "PowerShell '& rustphp.exe --version | Out-String' -> $(if ($ps -match 'RustPHP \d') { 'prints the version' } else { "no version text ('$(One-Line $ps)')" })"
    if ($ps -notmatch 'RustPHP \d') { $silent += 'PowerShell pipeline' }
    Add-Result 'cli-output-capture' '93, 809' ($silent.Count -eq 0) ("command-line output of the release (GUI-subsystem) rustphp.exe as scripts capture it: " + ($probe -join '; '))
    $vi = (Get-Item $app).VersionInfo
    Add-Result 'exe-version-resource' '93' ($vi.ProductName -eq 'RustPHP' -and $vi.FileDescription -eq 'RustPHP' -and $vi.CompanyName -and $vi.FileVersion -match '^\d+\.\d+\.\d+') "version resource (Explorer Properties > Details, Task Manager): ProductName '$($vi.ProductName)', FileDescription '$($vi.FileDescription)', CompanyName '$($vi.CompanyName)', FileVersion '$($vi.FileVersion)', OriginalFilename '$($vi.OriginalFilename)'"
    $sig = Get-AuthenticodeSignature -FilePath $app
    Add-Result 'exe-signature' '809' $true "Authenticode status of rustphp.exe: $($sig.Status) (unsigned until a real signing identity exists)" -Skip
} else {
    Add-Result 'portable-contents' '808, 809' $false 'no portable zip in the pack'
}

# --- 2. the IDE on the desktop: splash/welcome, About, built-in preview ----------------
function Gui-Run([string]$id, [string[]]$arguments, [int]$delay, [int[]]$captureAt, [string]$label) {
    $config = Join-Path $work "$id-config"; $system = Join-Path $work "$id-system"
    New-Item -ItemType Directory -Force $config, $system | Out-Null
    $shot = Join-Path $Out "$id-ide.png"
    $envs = @{ RUSTPHP_CONFIG_DIR = $config; RUSTPHP_SYSTEM_DIR = $system; RUSTPHP_TRUST_ALL = '1'; RUSTPHP_SMOKE_DELAY = "$delay"; RUSTPHP_SMOKE_DEADLINE = "$($delay + 45)" }
    $started = Get-Date
    $p = Run-Exe $app ($arguments + @('--screenshot', $shot)) 0 $envs -NoWait
    $desktop = @()
    foreach ($at in $captureAt) {
        $wait = $at - ((Get-Date) - $started).TotalSeconds
        if ($wait -gt 0) { Start-Sleep -Milliseconds ([int]($wait * 1000)) }
        if (-not $p.HasExited) { $d = Save-Desktop "$id-desktop-${at}s.png"; if ($d) { $desktop += (Split-Path -Leaf $d) } }
    }
    $closed = $p.WaitForExit(($delay + 90) * 1000)
    if (-not $closed) { try { $p.Kill() } catch {} }
    $log = Join-Path $system 'log\rustphp.log'
    if (Test-Path $log) { Copy-Item $log (Join-Path $Out "$id-rustphp.log") -Force }
    $size = if (Test-Path $shot) { (Get-Item $shot).Length } else { 0 }
    Add-Result $id '93, 682' ($closed -and $p.ExitCode -eq 0 -and $size -gt 20000) "$label; window closed itself: $closed (exit $(if ($closed) { $p.ExitCode } else { 'killed' })); IDE screenshot $size bytes; desktop captures: $($desktop -join ', ')"
}
if (Test-Path $app) {
    $sample = Join-Path $work 'sample project'
    New-Item -ItemType Directory -Force $sample | Out-Null
    Set-Content -Encoding utf8 (Join-Path $sample 'index.php') "<?php`ndeclare(strict_types=1);`n`nfinal class Greeter`n{`n    public function greet(string `$name): string`n    {`n        return 'Hello, ' . `$name;`n    }`n}`n`necho (new Greeter())->greet('RustPHP');`n"
    Set-Content -Encoding utf8 (Join-Path $sample 'composer.json') "{`n  `"name`": `"acceptance/sample`",`n  `"require`": { `"php`": `">=8.1`" }`n}`n"
    Set-Content -Encoding utf8 (Join-Path $sample 'page.html') "<!doctype html>`n<html><head><meta charset=`"utf-8`"><title>RustPHP preview acceptance</title>`n<style>body { font: 28px sans-serif; background: #123456; color: #fff; } #js { color: #ffd166; }</style></head>`n<body><h1>RustPHP built-in preview</h1><p id=`"js`">JavaScript did not run</p>`n<script>document.getElementById('js').textContent = 'JavaScript ran: 6 x 7 = ' + (6 * 7) + ' in ' + (navigator.userAgent.match(/Edg\/[\d.]+/) || ['unknown engine'])[0];</script></body></html>`n"
    Gui-Run 'gui-editor' @($sample, '--open-file', (Join-Path $sample 'index.php')) 14 @(1, 9) 'real rustphp.exe from the portable zip with a PHP project (startup splash, then the editor)'
    Gui-Run 'gui-about' @($sample, '--action', 'About') 10 @(7) 'Help > About through --action About'
    Gui-Run 'gui-webview2' @($sample, '--open-file', (Join-Path $sample 'page.html'), '--action', 'WebPreview.Open') 25 @(18, 23) 'built-in WebView2 preview of page.html through --action WebPreview.Open'
}

# --- 3. browsers, WebView2 preview and MSI (qa/windows pack 2) --------------------------
$pack2 = Join-Path $work 'pack2'
New-Item -ItemType Directory -Force $pack2 | Out-Null
Copy-Item $app $pack2 -ErrorAction SilentlyContinue
foreach ($f in 'windows_browser_acceptance.exe', 'windows_chromium_diagnostic.exe', 'windows_platform_acceptance.exe', 'windows_php_acceptance.exe', 'rustphp.wxs', 'pstorm.cmd', 'THIRD-PARTY-NOTICES.txt', 'pack-info.txt') {
    Copy-Item (Join-Path $Pack $f) $pack2 -ErrorAction SilentlyContinue
}
Copy-Item (Join-Path $repo 'qa\windows\run-chromium-diagnostic.ps1') $pack2 -Force
if ($MesaDir) { foreach ($dll in 'opengl32.dll', 'libgallium_wgl.dll', 'libglapi.dll') { Copy-Item (Join-Path $MesaDir $dll) $pack2 -ErrorAction SilentlyContinue } }
Run-SubScript 'msi-browsers-webview2' '808, 809, 682' $pack2 'run-windows-acceptance-2.ps1' @('-Gui') 'windows-acceptance-2-summary.txt'
$leftover = RustPhp-Registry
Add-Result 'msi-leaves-nothing' '808, 809' ($leftover.Count -eq 0) "RustPHP registry entries of the current user after the MSI checks: $(if ($leftover.Count) { $leftover -join ', ' } else { 'none' })"

# --- 4. the MSI the release recipe built: full per-user install -------------------------
if ($msi -and $leftover.Count -eq 0) {
    $dir = Join-Path $work 'msi-install'
    $pathBefore = User-Path
    $log = Join-Path $Out 'release-msi-install.log'
    $i = Run-Exe "$env:SystemRoot\System32\msiexec.exe" @('/i', $msi.FullName, '/qn', '/norestart', "INSTALLFOLDER=$dir", 'ASSOCIATE_FILES=1', 'CONTEXT_MENU=1', 'ADD_TO_PATH=1', '/l*v', $log) 600
    [RustPhpShell]::AssociationsChanged()
    $exe = Join-Path $dir 'rustphp.exe'
    $reg = RustPhp-Registry
    $onPath = (User-Path) -split ';' | Where-Object { $_.TrimEnd('\') -ieq $dir.TrimEnd('\') }
    $kind = if (Test-Path $exe) { One-Line ((Run-Exe $exe @('--verbose', '--version') 120).Out) } else { '' }
    $msiPstorm = Test-Path (Join-Path $dir 'pstorm.cmd')
    $ow = @{}
    foreach ($ext in '.php', '.phtml', '.twig', '.json') { try { $ow[$ext] = @([RustPhpShell]::OpenWith($ext) | Where-Object { $_ -match 'RustPHP|rustphp' }) } catch { $ow[$ext] = @() } }
    $offered = @($ow.Keys | Where-Object { $ow[$_].Count } | Sort-Object)
    $ok = $i.Code -eq 0 -and (Test-Path $exe) -and (Test-Path (Join-Path $dir 'pstorm.cmd')) -and $onPath -and $kind -match 'install: msi' -and $offered.Count -eq 4
    Add-Result 'release-msi-install' '808, 809' $ok "msiexec /i $($msi.Name) /qn with associations, context menu and PATH (exit $($i.Code)): rustphp.exe $(Test-Path $exe), pstorm.cmd $(Test-Path (Join-Path $dir 'pstorm.cmd')), on user PATH: $([bool]$onPath); registry: $($reg -join ', '); Explorer 'Open with' offers RustPHP for: $($offered -join ' '); $kind"
    $u = Run-Exe "$env:SystemRoot\System32\msiexec.exe" @('/x', $msi.FullName, '/qn', '/norestart') 900
    Start-Sleep 2
    $after = RustPhp-Registry
    $clean = $u.Code -eq 0 -and -not (Test-Path $exe) -and $after.Count -eq 0 -and (Same-PathList (User-Path) $pathBefore)
    Add-Result 'release-msi-uninstall' '808, 809' $clean "msiexec /x (exit $($u.Code)): files removed $(-not (Test-Path $exe)), registry left: $(if ($after.Count) { $after -join ', ' } else { 'none' }), user PATH entries as before: $(Same-PathList (User-Path) $pathBefore)"
    [Environment]::SetEnvironmentVariable('Path', $pathBefore, 'User')
} elseif ($msi) { Add-Result 'release-msi-install' '808, 809' $false 'skipped: RustPHP registry entries were left by the previous step' }

# --- 5. Inno Setup installer: every task on -----------------------------------------------
if ($setup) {
    $dir = Join-Path $work 'inno install'
    $pathBefore = User-Path
    $before = RustPhp-Registry
    $uninstallKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{51BF4178-916E-4112-97A6-4F82CB481F92}_is1'
    $tasks = 'addtopath,associate,associate\php,associate\phtml,associate\twig,associate\json,contextmenu,contextmenu\folder,contextmenu\file'
    $i = Run-Exe $setup.FullName @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/CURRENTUSER', "/DIR=$dir", "/TASKS=$tasks", "/LOG=$(Join-Path $Out 'inno-install.log')") 900
    [RustPhpShell]::AssociationsChanged()
    $exe = Join-Path $dir 'rustphp.exe'
    $installed = (Test-Path $exe) -and (Test-Path (Join-Path $dir 'pstorm.cmd')) -and (Test-Path (Join-Path $dir 'THIRD-PARTY-NOTICES.txt')) -and (Test-Path $uninstallKey)
    $display = if (Test-Path $uninstallKey) { $p = Get-ItemProperty $uninstallKey; "$($p.DisplayName) / $($p.Publisher) / $($p.DisplayVersion)" } else { '' }
    Add-Result 'inno-install' '808, 809' ($i.Code -eq 0 -and $installed -and $display -match '^RustPHP') "$($setup.Name) /VERYSILENT /CURRENTUSER /TASKS=$tasks (exit $($i.Code)); files and uninstall entry: $installed ($display)"

    # File associations: a RustPHP.<ext> ProgID with the open command, listed under OpenWithProgids.
    $bad = @()
    $command = "`"$exe`" `"%1`""
    foreach ($ext in '.php', '.phtml', '.twig', '.json') {
        $progid = "RustPHP$ext"
        if (-not (Reg-HasValue "Software\Classes\$ext\OpenWithProgids" $progid)) { $bad += "$ext not under OpenWithProgids" }
        if ((Reg-Default "Software\Classes\$progid\shell\open\command") -ne $command) { $bad += "$progid command is '$(Reg-Default "Software\Classes\$progid\shell\open\command")'" }
        if (-not (Reg-Default "Software\Classes\$progid\DefaultIcon")) { $bad += "$progid has no DefaultIcon" }
        if (-not (Reg-HasValue 'Software\RustPHP\Capabilities\FileAssociations' $ext)) { $bad += "$ext missing from Capabilities" }
    }
    if (-not (Reg-HasValue 'Software\RegisteredApplications' 'RustPHP')) { $bad += 'not in RegisteredApplications' }
    $defaultPhp = Reg-Default 'Software\Classes\.php'
    Add-Result 'inno-associations-registry' '809' ($bad.Count -eq 0) "ProgIDs RustPHP.php/.phtml/.twig/.json with command $command, OpenWithProgids, Default-apps capabilities$(if ($bad.Count) { ': ' + ($bad -join '; ') } else { ' all present' }); the .php default handler value stays '$defaultPhp' (RustPHP does not take the type over)"

    # What Explorer itself offers under "Open with" (the shell's handler enumeration),
    # including a Blade template (.blade.php is the .php type) and composer.json (.json).
    $bad = @(); $seen = @()
    foreach ($case in @(@('.php', 'index.php'), @('.php', 'welcome.blade.php'), @('.phtml', 'view.phtml'), @('.twig', 'base.html.twig'), @('.json', 'composer.json'))) {
        try {
            $handlers = [RustPhpShell]::OpenWith($case[0])
            $mine = @($handlers | Where-Object { $_ -match '^RustPHP\|' -or $_ -like "*$exe*" })
            if ($mine.Count) { $seen += "$($case[1]) -> $($mine[0].Split('|')[0])" } else { $bad += "$($case[1]): RustPHP not offered ($($handlers -join ', '))" }
        } catch { $bad += "$($case[1]): $_" }
    }
    Add-Result 'inno-open-with' '809' ($bad.Count -eq 0) ("Explorer 'Open with' handlers (SHAssocEnumHandlers): " + (($seen + $bad) -join '; '))

    # The icon Explorer shows for the "Open with" entry / ProgID is the RustPHP artwork.
    try {
        $iconSpec = Reg-Default 'Software\Classes\RustPHP.php\DefaultIcon'
        $iconFile = ($iconSpec -replace ',\s*-?\d+$', '').Trim('"')
        $bmp = [RustPhpShell]::ShellImage($iconFile, 48)
        $ref = Ico-Frame (Join-Path $repo 'packaging\windows\rustphp.ico') 48
        $diff = [RustPhpShell]::Difference($bmp, $ref)
        $bmp.Save((Join-Path $Out 'explorer-icon-progid-48.png'), [System.Drawing.Imaging.ImageFormat]::Png)
        Add-Result 'inno-association-icon' '93, 809' ((Test-Path $iconFile) -and $diff -lt 25) ("DefaultIcon '$iconSpec' exists and renders as the RustPHP icon (difference {0:N1})" -f $diff)
    } catch { Add-Result 'inno-association-icon' '93, 809' $false "DefaultIcon: $_" }

    # "Open with RustPHP": the registered command really opens the file in the IDE.
    $opened = $false; $detail = ''
    try {
        $target = Join-Path $work 'open-with\welcome.blade.php'
        New-Item -ItemType Directory -Force (Split-Path $target) | Out-Null
        Set-Content -Encoding utf8 $target "<h1>{{ `$title }}</h1>`n"
        $config = Join-Path $work 'open-with-config'; $system = Join-Path $work 'open-with-system'
        New-Item -ItemType Directory -Force $config, $system | Out-Null
        $shot = Join-Path $Out 'open-with-ide.png'
        $registered = Reg-Default 'Software\Classes\RustPHP.php\shell\open\command'
        $program = if ($registered -match '^"([^"]+)"') { $Matches[1] } else { '' }
        $p = Run-Exe $program @($target, '--screenshot', $shot) 0 @{ RUSTPHP_CONFIG_DIR = $config; RUSTPHP_SYSTEM_DIR = $system; RUSTPHP_TRUST_ALL = '1'; RUSTPHP_SMOKE_DELAY = '8' } -NoWait
        Start-Sleep 6
        Save-Desktop 'open-with-desktop.png' | Out-Null
        $closed = $p.WaitForExit(120000); if (-not $closed) { try { $p.Kill() } catch {} }
        $logText = if (Test-Path (Join-Path $system 'log\rustphp.log')) { Get-Content -Raw (Join-Path $system 'log\rustphp.log') } else { '' }
        $opened = $closed -and $p.ExitCode -eq 0 -and (Test-Path $shot)
        $detail = "registered command program '$program' started with welcome.blade.php: closed itself $closed, exit $(if ($closed) { $p.ExitCode } else { 'killed' }), screenshot $(Test-Path $shot), log mentions the file: $($logText -match 'welcome\.blade\.php')"
    } catch { $detail = "$_" }
    Add-Result 'inno-open-with-launch' '809' $opened $detail

    # Context menu and App Paths.
    $bad = @()
    if ((Reg-Default 'Software\Classes\Directory\shell\RustPHP') -ne 'Open Folder as RustPHP Project') { $bad += 'folder verb' }
    if ((Reg-Default 'Software\Classes\Directory\shell\RustPHP\command') -ne "`"$exe`" `"%1`"") { $bad += 'folder command' }
    if ((Reg-Default 'Software\Classes\Directory\Background\shell\RustPHP\command') -ne "`"$exe`" `"%V`"") { $bad += 'folder background command' }
    if ((Reg-Default 'Software\Classes\*\shell\RustPHP.Edit') -ne 'Edit with RustPHP') { $bad += 'file verb' }
    if ((Reg-Default 'Software\Classes\*\shell\RustPHP.Edit\command') -ne "`"$exe`" `"%1`"") { $bad += 'file command' }
    if ((Reg-Default 'Software\Microsoft\Windows\CurrentVersion\App Paths\rustphp.exe') -ne $exe) { $bad += 'App Paths' }
    Add-Result 'inno-context-menu' '809' ($bad.Count -eq 0) "'Open Folder as RustPHP Project', 'Edit with RustPHP' and App Paths\rustphp.exe$(if ($bad.Count) { ' wrong: ' + ($bad -join ', ') } else { ' registered with the installed rustphp.exe' })"

    # PATH: a new terminal (fresh environment from the registry) finds both launchers.
    $userPath = User-Path
    $onPath = @($userPath -split ';' | Where-Object { $_.TrimEnd('\') -ieq $dir.TrimEnd('\') }).Count -eq 1
    $fresh = [Environment]::GetEnvironmentVariable('Path', 'Machine') + ';' + $userPath
    $r1 = Run-Exe $env:ComSpec @('/d', '/c', "where rustphp && where pstorm && rustphp --verbose --version > $work\inno-v.txt 2>&1 && pstorm --version >> $work\inno-v.txt 2>&1") 180 @{ Path = $fresh }
    $text = $r1.Out + $r1.Err + $(if (Test-Path "$work\inno-v.txt") { Get-Content -Raw "$work\inno-v.txt" } else { '' })
    $first = @($text -split "`r?`n" | Where-Object { $_ -match 'rustphp\.exe$|pstorm\.cmd$' })
    $ok = $onPath -and $r1.Code -eq 0 -and $first.Count -ge 2 -and $first[0] -ieq $exe -and $first[1] -ieq (Join-Path $dir 'pstorm.cmd') -and $text -match 'install: installer'
    Add-Result 'inno-path-launchers' '93, 809' $ok ("user PATH has the install folder once: $onPath; in a fresh environment (exit $($r1.Code)): " + (One-Line $text))

    $unins = Get-ChildItem $dir -Filter 'unins*.exe' -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($unins) { $u = Run-Exe $unins.FullName @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART') 900; Start-Sleep 5 } else { $u = [pscustomobject]@{ Code = -1 } }
    $after = RustPhp-Registry
    $extra = @($after | Where-Object { $before -notcontains $_ })
    $clean = $u.Code -eq 0 -and -not (Test-Path $uninstallKey) -and -not (Test-Path $exe) -and $extra.Count -eq 0 -and (Same-PathList (User-Path) $pathBefore)
    Add-Result 'inno-uninstall' '808, 809' $clean "uninstaller exit $($u.Code): uninstall entry removed $(-not (Test-Path $uninstallKey)), rustphp.exe removed $(-not (Test-Path $exe)), folder left: $(if (Test-Path $dir) { @(Get-ChildItem $dir -Force | ForEach-Object Name) -join ', ' } else { 'gone' }), registry left: $(if ($extra.Count) { $extra -join ', ' } else { 'none' }), user PATH entries as before: $(Same-PathList (User-Path) $pathBefore) (before '$pathBefore', after '$(User-Path)')"
    [Environment]::SetEnvironmentVariable('Path', $pathBefore, 'User')
} else { Add-Result 'inno-install' '808, 809' $false 'no Inno Setup installer in the pack' }

# --- 6. MSIX (test-signed copy of the Store package) -------------------------------------
if ($msix) {
    $msixDir = Join-Path $work 'msix'
    New-Item -ItemType Directory -Force $msixDir | Out-Null
    Copy-Item $msix.FullName, (Join-Path $Pack 'rustphp-msix-test.cer') $msixDir
    $elevated = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
    $msixArgs = @('-Package', (Join-Path $msixDir $msix.Name), '-Gui')
    if ($elevated) { $msixArgs += '-MachineCert' }
    Run-SubScript 'msix-install' '93, 808, 809' $msixDir 'run-msix-acceptance.ps1' $msixArgs 'msix-acceptance-summary.txt'
    if ($storeMsix) {
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        $z = [IO.Compression.ZipFile]::OpenRead($storeMsix.FullName)
        try { $signed = [bool]$z.GetEntry('AppxSignature.p7x'); $r = New-Object IO.StreamReader($z.GetEntry('AppxManifest.xml').Open()); [xml]$m = $r.ReadToEnd(); $r.Close() } finally { $z.Dispose() }
        $types = @($m.SelectNodes("//*[local-name()='FileType']") | ForEach-Object InnerText)
        $id = $m.Package.Identity
        $ok = -not $signed -and ($types -contains '.php') -and ($types -contains '.phtml') -and ($types -contains '.twig') -and ($types -contains '.json') -and -not ($types -contains '.py')
        Add-Result 'msix-store-package' '93, 809' $ok "$($storeMsix.Name): unsigned for Store upload ($(-not $signed)); identity $($id.Name) / $($id.Publisher) $($id.Version) $($id.ProcessorArchitecture) (placeholders until the Partner Center identity exists); file types: $($types -join ' ')"
    }
} else { Add-Result 'msix-install' '93, 808, 809' $false 'no test-signed MSIX in the pack' }

# --- 7. native PHP on Windows ---------------------------------------------------------------
if (-not $Php) { $cmd = Get-Command php.exe -ErrorAction SilentlyContinue | Select-Object -First 1; if ($cmd) { $Php = $cmd.Source } }
if ($Php -and (Test-Path $Php) -and (Test-Path (Join-Path $pack2 'windows_php_acceptance.exe'))) {
    Copy-Item (Join-Path $repo 'qa\windows\check-native-icon.ps1'), (Join-Path $repo 'qa\windows\run-php-acceptance.ps1') $pack2 -Force
    Get-ChildItem $pack2 -File | Where-Object { $_.Name -notmatch '(summary\.txt|report\.json|stderr\.txt|SHA256SUMS)$' } |
        ForEach-Object { "$((Get-FileHash $_.FullName -Algorithm SHA256).Hash.ToLower())  $($_.Name)" } | Set-Content -Encoding ascii (Join-Path $work 'sums.txt')
    Move-Item (Join-Path $work 'sums.txt') (Join-Path $pack2 'SHA256SUMS') -Force
    Run-SubScript 'windows-php' '488' $pack2 'run-php-acceptance.ps1' @('-Php', $Php) 'php-acceptance-summary.txt'
} else { Add-Result 'windows-php' '488' $false 'no Windows php.exe or helper' -Skip }

# --- results -----------------------------------------------------------------------------------
$fails = @($results | Where-Object status -eq 'fail')
$doc = [ordered]@{
    pack = $(if (Test-Path $packInfo) { (Get-Content $packInfo) -join '; ' } else { '' })
    windows = "$($os.Caption) $($os.Version)"
    finished = (Get-Date -Format s)
    totals = (($results | Group-Object status | ForEach-Object { "$($_.Count) $($_.Name)" }) -join ', ')
    results = $results
}
$doc | ConvertTo-Json -Depth 6 | Set-Content -Encoding utf8 (Join-Path $Out 'ci-results.json')
$md = New-Object System.Collections.Generic.List[string]
$md.Add('# RustPHP Windows packaging acceptance results'); $md.Add('')
$md.Add("Pack: $($doc.pack)  "); $md.Add("Windows: $($doc.windows)  "); $md.Add("Finished: $($doc.finished)  "); $md.Add("Totals: $($doc.totals)"); $md.Add('')
$md.Add('| Check | Roadmap | Status | Detail |'); $md.Add('| --- | --- | --- | --- |')
foreach ($r in $results) { $md.Add("| $($r.id) | $($r.roadmap) | $($r.status.ToUpper()) | $(($r.detail -replace '\|', '/') -replace '\r?\n', ' ') |") }
$md | Set-Content -Encoding utf8 (Join-Path $Out 'ci-results.md')
Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
Write-Host ''
Write-Host "Totals: $($doc.totals). Results: $Out\ci-results.md"
if ($fails.Count) { exit 1 }
