import hashlib
import importlib.util
import json
import shutil
import sqlite3
import stat
import tempfile
import unittest
from pathlib import Path


MODULE_PATH = Path(__file__).resolve().parents[1] / "scripts/agent_me_sqlite_staging.py"
spec = importlib.util.spec_from_file_location("sqlite_staging", MODULE_PATH)
staging = importlib.util.module_from_spec(spec)
spec.loader.exec_module(staging)


def create_source(path):
    db = sqlite3.connect(path)
    db.execute("CREATE TABLE work(value TEXT)")
    db.execute("PRAGMA journal_mode=WAL")
    db.execute("INSERT INTO work VALUES('committed WAL work')")
    db.commit()
    return db


def source_digests(path):
    paths = [path, Path(str(path) + "-wal")]
    return {str(p): hashlib.sha256(p.read_bytes()).hexdigest() for p in paths}


def values(path):
    with sqlite3.connect(path.as_uri() + "?mode=ro&immutable=1", uri=True) as db:
        return [row[0] for row in db.execute("SELECT value FROM work ORDER BY rowid")]


class SQLiteStagingTests(unittest.TestCase):
    def test_stages_wal_consistent_private_standalone_copy_then_cleans_up(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / "source.sqlite3"
            writer = create_source(source)
            before = source_digests(source)
            with staging.processing_snapshot(source) as (processing, info):
                self.assertTrue(info["staged"], "An adequately sized local volume must receive a processing copy")
                self.assertNotEqual(processing, source)
                self.assertEqual(values(processing), ["committed WAL work"])
                self.assertEqual(stat.S_IMODE(processing.stat().st_mode), 0o600)
                self.assertEqual(stat.S_IMODE(processing.parent.stat().st_mode), 0o700)
                self.assertEqual(info["snapshot_sha256"], hashlib.sha256(processing.read_bytes()).hexdigest())
                standalone = root / "standalone.sqlite3"
                shutil.copyfile(processing, standalone)
                self.assertEqual(values(standalone), ["committed WAL work"])
                with sqlite3.connect(processing.as_uri() + "?mode=ro&immutable=1", uri=True) as db:
                    self.assertEqual(db.execute("PRAGMA journal_mode").fetchone()[0], "delete")
            self.assertFalse(processing.exists(), "Ephemeral processing data must be removed after use")
            self.assertEqual(before, source_digests(source), "Read-only staging must not change source main/WAL bytes")
            writer.close()

    def test_completed_kept_snapshot_is_private_and_reused_when_live_source_grows(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source, kept = root / "source.sqlite3", root / "vault/fixed.sqlite3"
            writer = create_source(source)
            with staging.processing_snapshot(source, keep_path=kept) as (_, first):
                self.assertTrue(kept.is_file())
                digest = first["snapshot_sha256"]
            receipt = Path(str(kept) + ".receipt.json")
            self.assertEqual(stat.S_IMODE(kept.stat().st_mode), 0o600)
            self.assertEqual(stat.S_IMODE(receipt.stat().st_mode), 0o600)
            self.assertEqual(json.loads(receipt.read_text())["snapshot_sha256"], digest)
            writer.execute("INSERT INTO work VALUES('new live work after capture')")
            writer.commit()
            before = source_digests(source)
            with staging.processing_snapshot(source, keep_path=kept) as (processing, info):
                self.assertTrue(info["reused_kept_snapshot"])
                self.assertEqual(info["snapshot_sha256"], digest)
                self.assertEqual(values(processing), ["committed WAL work"])
            with staging.processing_snapshot(source, keep_path=kept, reserve_bytes=10**30) as (processing, info):
                self.assertFalse(info["staged"])
                self.assertEqual(processing, kept)
                self.assertTrue(info["reused_kept_snapshot"])
                self.assertEqual(values(processing), ["committed WAL work"])
            self.assertEqual(before, source_digests(source))
            writer.close()
            tampered = bytearray(kept.read_bytes())
            tampered[-1] ^= 1
            kept.write_bytes(tampered)
            with self.assertRaisesRegex(ValueError, "checksum"):
                with staging.processing_snapshot(source, keep_path=kept, reserve_bytes=10**30):
                    self.fail("A checksum-mismatched keeper must never be reused, even on low space")
            self.assertEqual(kept.read_bytes(), tampered)

    def test_insufficient_space_falls_back_without_creating_a_snapshot(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source, kept = root / "source.sqlite3", root / "vault/fixed.sqlite3"
            writer = create_source(source)
            with staging.processing_snapshot(source, keep_path=kept, reserve_bytes=10**30) as (processing, info):
                self.assertEqual(processing, source)
                self.assertFalse(info["staged"])
                self.assertIsNone(info["snapshot_sha256"])
                self.assertFalse(kept.exists())
            writer.close()

    def test_refuses_to_overwrite_existing_unverified_kept_file(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source, kept = root / "source.sqlite3", root / "fixed.sqlite3"
            writer = create_source(source)
            kept.write_bytes(b"unverified existing file")
            with self.assertRaises(FileExistsError):
                with staging.processing_snapshot(source, keep_path=kept):
                    self.fail("An unverified snapshot must not be silently reused or replaced")
            self.assertEqual(kept.read_bytes(), b"unverified existing file")
            writer.close()


if __name__ == "__main__":
    unittest.main()
