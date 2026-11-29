"""Exercise the real host proof's private fixture file boundary."""
import json
import os
import stat
import tempfile
import unittest
from pathlib import Path

from host_transport_runtime import write_private


class PrivateFixtureFiles(unittest.TestCase):
    def test_private_fixture_creation_is_exclusive_under_permissive_umask(self):
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / 'fixture.json'
            value = {'workspace': 'owned host fixture'}
            previous_umask = os.umask(0)
            try:
                write_private(path, value)
            finally:
                os.umask(previous_umask)
            self.assertEqual(json.loads(path.read_text()), value)
            self.assertEqual(stat.S_IMODE(path.stat().st_mode), 0o600)
            with self.assertRaises(FileExistsError):
                write_private(path, 'must not replace existing evidence')
            self.assertEqual(json.loads(path.read_text()), value)


if __name__ == '__main__':
    unittest.main()
