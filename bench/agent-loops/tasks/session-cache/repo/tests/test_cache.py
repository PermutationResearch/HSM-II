import unittest

from sessioncache import SessionCache


class CacheTest(unittest.TestCase):
    def setUp(self):
        self.now = 0
        self.cache = SessionCache(2, 10, lambda: self.now)

    def test_set_and_get(self):
        self.cache.set("a", 1)
        self.assertEqual(self.cache.get("a"), 1)
        self.assertIsNone(self.cache.get("b"))

    def test_expiry(self):
        self.cache.set("a", 1)
        self.now = 11
        self.assertIsNone(self.cache.get("a"))

    def test_capacity(self):
        for key in "abc":
            self.cache.set(key, key)
        self.assertIsNone(self.cache.get("a"))
        self.assertEqual(self.cache.get("c"), "c")
