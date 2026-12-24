import unittest

from textwrapper.wrap import quote, wrap


class WrapTest(unittest.TestCase):
    def test_short(self):
        self.assertEqual(wrap("a short line", 40), ["a short line"])

    def test_two_lines(self):
        self.assertEqual(wrap("hello big world", 11), ["hello big", "world"])

    def test_quote(self):
        self.assertEqual(quote("hi there", 40), ["> hi there"])
