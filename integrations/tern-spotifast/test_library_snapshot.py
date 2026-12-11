"""Playlist picker metadata at the file boundary. No network or credentials."""

import json
from pathlib import Path
import tempfile
import unittest

from library_snapshot import MAX_BYTES, snapshot


class LibrarySnapshotTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="spoti-library-", dir="/private/tmp")
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.path = self.root / "session.json"
        self.cache = self.root / "cache"
        self.a = "spotify:playlist:" + "A" * 22
        self.b = "spotify:playlist:" + "B" * 22
        self.path.write_text(json.dumps({"recent_contexts": [self.b], "rootlist": {
            "account_id": "listener", "entries": [{"Playlist": self.a}, {"Playlist": self.b}]}}))

    def write_names(self, account="listener"):
        folder = self.cache / "library"
        folder.mkdir(parents=True, exist_ok=True)
        (folder / ("listener".encode().hex() + ".json")).write_text(json.dumps({
            "version": 1, "account_id": account, "data": [{"uri": self.a, "name": "Montréal Nights"}]}))

    def test_recent_first_and_deduplicated(self):
        result = snapshot(self.path)
        self.assertEqual([r["uri"] for r in result["rows"]], [self.b, self.a])
        self.assertTrue(result["rows"][0]["recent"])
        self.assertFalse(result["rows"][1]["named"])

    def test_names_are_scoped_to_the_saved_account(self):
        self.write_names()
        self.assertEqual(snapshot(self.path, self.cache)["rows"][1]["title"], "Montréal Nights")
        self.write_names("someone-else")
        self.assertFalse(snapshot(self.path, self.cache)["rows"][1]["named"])

    def test_public_title_does_not_change_playlist_identity(self):
        before = snapshot(self.path)
        result = snapshot(self.path, titles={self.b: {"title": "Evening 🌙"}})
        self.assertEqual(result["rows"][0]["title"], "Evening 🌙")
        self.assertEqual(result["version"], before["version"], "Title updates must not invalidate an in-flight playlist click")

    def test_malformed_and_missing_metadata_remain_usable(self):
        self.path.unlink()
        self.assertFalse(snapshot(self.path)["available"])
        self.path.write_text("{")
        self.assertFalse(snapshot(self.path)["available"])
        self.path.write_bytes(b" " * (MAX_BYTES + 1))
        self.assertFalse(snapshot(self.path)["available"])

    def test_only_playlists_can_be_selected(self):
        self.path.write_text(json.dumps({"recent_contexts": ["file:///tmp/music", "spotify:track:" + "C" * 22],
                                         "rootlist": {"entries": [{"Playlist": "spotify:playlist:--help"}]}}))
        self.assertEqual(snapshot(self.path)["rows"], [])


if __name__ == "__main__":
    unittest.main(verbosity=2)
