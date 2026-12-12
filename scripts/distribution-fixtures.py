"""Source contract fixtures. Deliberately not executed during feature implementation."""
from pathlib import Path
import unittest
ROOT = Path(__file__).resolve().parents[1]
class DistributionContracts(unittest.TestCase):
    def test_release_matrix_and_disabled_jobs(self):
        workflow = (ROOT / '.github/workflows/release.yml').read_text()
        for name in ('aarch64-unknown-linux-gnu', 'x86_64-unknown-linux-gnu', 'aarch64-pc-windows-msvc', 'x86_64-pc-windows-msvc', 'universal', 'SHA256SUMS'):
            self.assertIn(name, workflow)
        self.assertNotIn('softprops/action-gh-release', workflow)
        self.assertIn('if: ${{ false }}', workflow)
    def test_msi_associations_are_quoted(self):
        source = (ROOT / 'packaging/windows/rustphp.wxs').read_text()
        for suffix in ('php', 'phtml', 'twig', 'json'):
            self.assertIn(f'Key="Software\\Classes\\.{suffix}\\OpenWithProgids" Name="RustPHP.{suffix}"', source)
        self.assertIn('&quot;[#RustPHPExe]&quot; &quot;%1&quot;', source)
        self.assertIn('&quot;[INSTALLFOLDER]rustphp.exe&quot; &quot;%1&quot;', source)
    def test_archive_and_launcher_contract(self):
        tar = (ROOT / 'packaging/linux/build-tar.sh').read_text()
        self.assertIn('tar -C "$stage"', tar)
        self.assertIn(' pstorm ', tar)
        self.assertIn('Contents/bin/pstorm', (ROOT / 'packaging/macos/build-app.sh').read_text())
        for name in ('packaging/linux/pstorm', 'packaging/windows/pstorm.cmd'):
            self.assertTrue((ROOT / name).is_file(), name)
    def test_desktop_entry_and_appstream_validate(self):
        import shutil, subprocess
        desktop = ROOT / 'packaging/linux/rustphp.desktop'
        meta = ROOT / 'packaging/linux/dev.rustphp.RustPHP.metainfo.xml'
        if shutil.which('desktop-file-validate'):
            subprocess.run(['desktop-file-validate', str(desktop)], check=True)
        if shutil.which('appstreamcli'):
            subprocess.run(['appstreamcli', 'validate', '--no-net', str(meta)], check=True, stdout=subprocess.DEVNULL)
        if shutil.which('xmllint'):
            for xml in ('packaging/linux/rustphp-mime.xml', 'packaging/windows/rustphp.wxs', 'packaging/windows/msix/AppxManifest.xml.in'):
                subprocess.run(['xmllint', '--noout', str(ROOT / xml)], check=True)
    def test_icons_are_generated(self):
        import subprocess, sys
        subprocess.run([sys.executable, str(ROOT / 'packaging/generate-icons.py'), '--check'], check=True)
    def test_windows_executable_embeds_icon(self):
        import os, shutil, subprocess, sys, tempfile
        icon = ROOT / 'packaging/windows/rustphp.ico'
        build = ROOT / 'crates/rustphp/build.rs'
        self.assertTrue(icon.is_file())
        self.assertIn('cargo:rustc-link-arg-bin=rustphp=', build.read_text())
        if sys.platform != 'linux' or not all(shutil.which(tool) for tool in (
            'rustc', 'x86_64-w64-mingw32-windres', 'llvm-readobj'
        )):
            return
        with tempfile.TemporaryDirectory(prefix='icon-resource-') as tmp:
            out = Path(tmp)
            script = out / 'build-script'
            subprocess.run(['rustc', '--edition=2021', str(build), '-o', str(script)], check=True)
            env = {**os.environ, 'CARGO_MANIFEST_DIR': str(ROOT / 'crates/rustphp'),
                   'CARGO_CFG_TARGET_OS': 'windows', 'CARGO_CFG_TARGET_ENV': 'gnu',
                   'TARGET': 'x86_64-pc-windows-gnu', 'OUT_DIR': tmp, 'CARGO_PKG_VERSION': '1.2.3-beta.4'}
            subprocess.run([str(script)], env=env, check=True, capture_output=True)
            resources = subprocess.run(['llvm-readobj', '--coff-resources', str(out / 'rustphp-res.o')],
                                       check=True, capture_output=True, text=True).stdout
            self.assertIn('Type: ICON (ID 3)', resources)
            self.assertIn('Type: GROUP_ICON (ID 14)', resources)
            self.assertIn('VERSIONINFO (ID 16)', resources)
            self.assertIn('1 VERSIONINFO\nFILEVERSION 1,2,3,0\n', (out / 'rustphp.rc').read_text())
            self.assertIn('VALUE "ProductName", "RustPHP\\0"', (out / 'rustphp.rc').read_text())
            if shutil.which('llvm-rc'):
                env.update(CARGO_CFG_TARGET_ENV='msvc', TARGET='aarch64-pc-windows-msvc')
                subprocess.run([str(script)], env=env, check=True, capture_output=True)
                resources = subprocess.run(['llvm-readobj', '--coff-resources', str(out / 'rustphp.res')],
                                           check=True, capture_output=True, text=True).stdout
                self.assertIn('Resource type (int): ICON (ID 3)', resources)
                self.assertIn('Resource type (int): GROUP_ICON (ID 14)', resources)
                self.assertIn('(ID 16)', resources)
    def test_release_notes_template(self):
        import subprocess
        out = subprocess.run(['bash', str(ROOT / 'scripts/release-notes.sh'), 'X.Y.Z', str(ROOT / 'packaging/release-notes-template.md')],
                             check=True, capture_output=True, text=True).stdout
        for heading in ('### Highlights', '### PHP', '### Downloads', 'pstorm'):
            self.assertIn(heading, out)

if __name__ == '__main__':
    unittest.main()
