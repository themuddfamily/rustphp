"""Exercise the production staging script with disposable signing and packaging tools."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
import zipfile


@unittest.skipUnless(os.name == "posix" and shutil.which("pwsh"), "requires POSIX and pwsh")
class SigningTests(unittest.TestCase):
    def test_stage_and_verify(self):
        for fault in ("", "sign", "verify", "timestamp", "signer", "archive"):
            with self.subTest(fault=fault), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                scripts = root / "packaging/windows"
                scripts.mkdir(parents=True)
                script = scripts / "build-signed.ps1"
                shutil.copy(Path(__file__).resolve().parents[2] / "packaging/windows" / script.name, script)
                exe = root / "target/aarch64-pc-windows-msvc/release/rustphp.exe"
                exe.parent.mkdir(parents=True)
                exe.write_bytes(b"app")
                tool = root / "signtool.exe"
                tool.write_text("""#!/bin/sh
for file do :; done
if [ "$1" = "$FAULT" ]; then exit 1; fi
if [ "$1" = sign ]; then printf signed >> "$file"; fi
""")
                tool.chmod(0o755)
                params = 'param([string]$Target,[switch]$NoBuild)\n$dir = "$env:CARGO_TARGET_DIR/windows"\n'
                (scripts / "build.ps1").write_text(params + """
New-Item -ItemType Directory -Path $dir
Set-Content "$dir/app-setup.exe" setup
$exe = "$env:CARGO_TARGET_DIR/$Target/release/rustphp.exe"
if ($env:FAULT -eq 'archive') { $exe = "target/$Target/release/rustphp.exe" }
Compress-Archive -LiteralPath $exe -DestinationPath "$dir/app-portable.zip"
""")
                (scripts / "build-msi.ps1").write_text(params + 'Set-Content "$dir/app.msi" msi')
                command = """
$ErrorActionPreference = 'Stop'
function Get-AuthenticodeSignature([string]$LiteralPath) {
    [pscustomobject]@{
        Status = 'Valid'
        SignerCertificate = @{Thumbprint = $(if ($env:FAULT -ne 'signer') { 'A' * 40 })}
        TimeStamperCertificate = ($env:FAULT -ne 'timestamp')
    }
}
& ./packaging/windows/build-signed.ps1 -Target aarch64-pc-windows-msvc -NoBuild -Thumbprint ('A' * 40) -TimestampUrl https://example.invalid -OutDir 'signed files'
"""
                result = subprocess.run(
                    ["pwsh", "-NoProfile", "-NonInteractive", "-Command", command], cwd=root,
                    env=dict(os.environ, PATH=f"{root}:{os.environ['PATH']}", FAULT=fault, CARGO_TARGET_DIR=""),
                    capture_output=True, text=True, timeout=30,
                )
                self.assertEqual(exe.read_bytes(), b"app")
                self.assertFalse(list(root.glob("*.tmp")))
                output = root / "signed files"
                self.assertEqual(result.returncode == 0, not fault, result.stderr)
                self.assertEqual(output.exists(), not fault)
                if not fault:
                    for name in ("app-setup.exe", "app.msi"):
                        self.assertTrue((output / name).read_bytes().endswith(b"signed"))
                    with zipfile.ZipFile(output / "app-portable.zip") as archive:
                        self.assertEqual(archive.read("rustphp.exe"), b"appsigned")
