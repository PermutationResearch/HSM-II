import tempfile
import unittest
from pathlib import Path
from security import authorized, write_skill


class SecurityTests(unittest.TestCase):
    def test_credential_required_and_compared_as_bytes(self):
        self.assertFalse(authorized('', ''))
        self.assertFalse(authorized('Bearer forged', 'fixture'))
        self.assertFalse(authorized('Bearer éééé', 'abcd'))
        self.assertTrue(authorized('Bearer fixture', 'fixture'))

    def test_traversal_is_refused_before_any_write(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / 'skills'
            for name in ('x/../../victim', '..', '/tmp/victim', 'a.b'):
                with self.assertRaises(ValueError):
                    write_skill(root, name, 'bad')
            self.assertFalse(root.exists())

    def test_existing_symlink_cannot_overwrite_outside_file(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / 'skills'; root.mkdir()
            victim = Path(directory) / 'victim'; victim.write_text('kept')
            (root / 'hsmii_example.md').symlink_to(victim)
            with self.assertRaises(OSError):
                write_skill(root, 'example', 'bad')
            self.assertEqual(victim.read_text(), 'kept')

    def test_valid_skill_is_written_inside_private_directory(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / 'skills'
            write_skill(root, 'example-1', 'skill content')
            self.assertEqual((root / 'hsmii_example-1.md').read_text(), 'skill content')
            self.assertEqual((root / 'hsmii_example-1.md').stat().st_mode & 0o777, 0o600)


if __name__ == '__main__':
    unittest.main()
