"""Invalid signing requests must fail before building or contacting Apple."""
import os
from pathlib import Path
import subprocess
import unittest


class SigningRequests(unittest.TestCase):
    def test_invalid_notarization_requests(self):
        script = Path(__file__).resolve().parents[2] / 'packaging/macos/build-app.sh'
        for identity, options, message in [
            ('', [], 'needs CODESIGN_IDENTITY'),
            ('Developer ID Application: Fixture', ['--no-dmg'], 'requires a disk image'),
            ('-', [], 'requires a Developer ID signature'),
        ]:
            with self.subTest(identity=identity, options=options):
                env = dict(os.environ, NOTARY_PROFILE='fixture', CODESIGN_IDENTITY=identity)
                result = subprocess.run(['bash', str(script), '--no-build', *options],
                                        env=env, capture_output=True, text=True)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(message, result.stderr)
