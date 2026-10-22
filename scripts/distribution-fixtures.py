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
    def test_release_notes_template(self):
        import subprocess
        out = subprocess.run(['bash', str(ROOT / 'scripts/release-notes.sh'), 'X.Y.Z', str(ROOT / 'packaging/release-notes-template.md')],
                             check=True, capture_output=True, text=True).stdout
        for heading in ('### Highlights', '### PHP', '### Downloads', 'pstorm'):
            self.assertIn(heading, out)

if __name__ == '__main__':
    unittest.main()
