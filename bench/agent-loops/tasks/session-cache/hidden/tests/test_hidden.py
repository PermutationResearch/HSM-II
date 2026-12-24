import unittest

from sessioncache import SessionCache


class HiddenTest(unittest.TestCase):
    def setUp(self):
        self.now = 0
        self.cache = SessionCache(2, 10, lambda: self.now)

    def test_reading_protects_from_eviction(self):
        self.cache.set("a", 1)
        self.cache.set("b", 2)
        self.cache.get("a")
        self.cache.set("c", 3)
        self.assertEqual(self.cache.get("a"), 1)
        self.assertIsNone(self.cache.get("b"))

    def test_expired_go_before_live(self):
        self.cache.set("live", 1)
        self.now = 5
        self.cache.set("live", 1)
        self.cache.set("old", 2)
        self.now = 12
        self.cache.set("live", 3)
        self.cache.get("old")
        self.now = 16
        self.cache.set("new", 4)
        self.assertEqual(self.cache.get("live"), 3)
        self.assertEqual(self.cache.get("new"), 4)

    def test_overwriting_evicts_nobody(self):
        self.cache.set("a", 1)
        self.cache.set("b", 2)
        self.cache.set("b", 3)
        self.assertEqual((self.cache.get("a"), self.cache.get("b")), (1, 3))

    def test_overwriting_counts_as_use(self):
        self.cache.set("a", 1)
        self.cache.set("b", 2)
        self.cache.set("a", 3)
        self.cache.set("c", 4)
        self.assertEqual(self.cache.get("a"), 3)
        self.assertIsNone(self.cache.get("b"))

    def test_expires_at_exactly_ttl(self):
        self.cache.set("a", 1)
        self.now = 10
        self.assertIsNone(self.cache.get("a"))

    def test_reading_does_not_extend_life(self):
        self.cache.set("a", 1)
        self.now = 9
        self.assertEqual(self.cache.get("a"), 1)
        self.now = 11
        self.assertIsNone(self.cache.get("a"))

    def test_length_counts_live_only(self):
        self.cache.set("a", 1)
        self.now = 10
        self.assertEqual(len(self.cache), 0)

    def test_falsy_values_are_kept(self):
        self.cache.set("a", 0)
        self.assertEqual(self.cache.get("a", "missing"), 0)
