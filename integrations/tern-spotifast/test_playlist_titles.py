"""Opt-in title caching with an injected external lookup; no network requests."""

from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from playlist_titles import BATCH, MAX_BYTES, enabled, load, resolve, store


class PlaylistTitlesTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="spoti-titles-", dir="/private/tmp")
        self.addCleanup(self.tmp.cleanup)
        self.path = Path(self.tmp.name) / "titles.json"
        self.uri = "spotify:playlist:" + "A" * 22
        self.rows = [{"uri": self.uri, "source": "link"}]

    def test_lookup_needs_explicit_opt_in(self):
        permission = self.path.with_name("permission.json")
        with patch.dict("os.environ", {}, clear=True):
            self.assertFalse(enabled(permission))
            permission.write_text('{"enabled":true}')
            self.assertTrue(enabled(permission))
        with patch.dict("os.environ", {"TERN_SPOTIFAST_PUBLIC_TITLES": "0"}):
            self.assertFalse(enabled(permission))

    def test_fresh_title_is_reused_without_refreshing(self):
        first, remaining = resolve(self.rows, {}, lambda uri: "Montréal 🌙", now=100)
        self.assertEqual(first[self.uri]["title"], "Montréal 🌙")
        again, remaining = resolve(self.rows, first, lambda uri: "Unexpected replacement", now=101)
        self.assertEqual(again, first)
        self.assertEqual(remaining, 0)

    def test_failed_lookup_preserves_name_and_backs_off(self):
        old = {self.uri: {"title": "Saved name", "expires_at": 0}}
        result, _ = resolve(self.rows, old, lambda uri: None, now=100)
        self.assertEqual(result[self.uri]["title"], "Saved name")
        again, _ = resolve(self.rows, result, lambda uri: "Too soon", now=101)
        self.assertEqual(again, result)

    def test_large_library_is_resolved_in_bounded_batches(self):
        rows = [{"uri": "spotify:playlist:" + f"{i:022d}", "source": "link"} for i in range(BATCH + 5)]
        first, remaining = resolve(rows, {}, lambda uri: "Title " + uri[-2:], now=100)
        self.assertEqual(len(first), BATCH)
        self.assertEqual(remaining, 5)
        final, remaining = resolve(rows, first, lambda uri: "Title " + uri[-2:], now=101)
        self.assertEqual(len(final), len(rows))
        self.assertEqual(remaining, 0)

    def test_cache_round_trip_and_size_limit(self):
        titles = {self.uri: {"title": "My playlist", "expires_at": 200}}
        self.assertTrue(store(self.path, titles))
        self.assertEqual(load(self.path), titles)
        self.path.write_bytes(b" " * (MAX_BYTES + 1))
        self.assertEqual(load(self.path), {})


if __name__ == "__main__":
    unittest.main(verbosity=2)
