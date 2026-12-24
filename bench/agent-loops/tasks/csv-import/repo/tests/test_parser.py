import unittest

from csvimport.contacts import import_contacts
from csvimport.parser import parse_csv


class ParserTest(unittest.TestCase):
    def test_plain_rows(self):
        self.assertEqual(parse_csv("a,b\n1,2\n"), [["a", "b"], ["1", "2"]])

    def test_quoted_comma(self):
        self.assertEqual(parse_csv('"Doe, Jo",1\n'), [["Doe, Jo", "1"]])

    def test_blank_lines_are_ignored(self):
        self.assertEqual(parse_csv("a\n\nb\n"), [["a"], ["b"]])

    def test_contacts(self):
        self.assertEqual(import_contacts("name,phone\nAda,1\n"), [{"name": "Ada", "phone": "1"}])
