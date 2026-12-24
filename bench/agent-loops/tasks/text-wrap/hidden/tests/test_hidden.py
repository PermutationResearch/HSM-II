import random
import unittest

from textwrapper.wrap import quote, wrap


class HiddenTest(unittest.TestCase):
    def test_exact_fit(self):
        self.assertEqual(wrap("ab cd ef", 5), ["ab cd", "ef"])
        self.assertEqual(wrap("ab cd", 4), ["ab", "cd"])

    def test_long_words(self):
        self.assertEqual(wrap("abcdefgh", 3), ["abc", "def", "gh"])
        self.assertEqual(wrap("x abcdefgh y", 4), ["x", "abcd", "efgh", "y"])
        self.assertEqual(wrap("x abcdefg y", 5), ["x", "abcde", "fg y"])

    def test_spaces_and_line_ends(self):
        self.assertEqual(wrap("a  b\nc\td ", 40), ["a b c d"])

    def test_paragraphs(self):
        self.assertEqual(wrap("\n\none\n\n \n\ntwo\n\n", 40), ["one", "", "two"])

    def test_nothing(self):
        self.assertEqual(wrap("", 5), [])
        self.assertEqual(wrap(" \n\n ", 5), [])

    def test_width(self):
        for width in (0, -1):
            with self.assertRaises(ValueError):
                wrap("a", width)

    def test_quote(self):
        self.assertEqual(quote("ab cd\n\nef", 6), ["> ab", "> cd", ">", "> ef"])
        self.assertEqual(quote("abcd ef", 9), ["> abcd ef"])

    def test_never_too_long_and_nothing_lost(self):
        rng = random.Random(3)
        for _ in range(500):
            words = ["x" * rng.randint(1, 12) for _ in range(rng.randint(1, 12))]
            width = rng.randint(1, 15)
            lines = wrap(" ".join(words), width)
            self.assertTrue(all(0 < len(line) <= width for line in lines), lines)
            self.assertEqual(sum(line.count("x") for line in lines), sum(map(len, words)))
