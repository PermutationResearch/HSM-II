import unittest

from csvimport.contacts import import_contacts
from csvimport.parser import CsvError, parse_csv


class HiddenTest(unittest.TestCase):
    def test_line_break_in_quotes(self):
        self.assertEqual(parse_csv('a,"x\ny"\nb,c\n'), [["a", "x\ny"], ["b", "c"]])

    def test_windows_line_break_is_kept_inside_quotes(self):
        self.assertEqual(parse_csv('a,"x\r\ny"\r\nb,c\r\n'), [["a", "x\r\ny"], ["b", "c"]])

    def test_blank_line_inside_quotes_is_kept(self):
        self.assertEqual(parse_csv('"x\n\ny"\n'), [["x\n\ny"]])

    def test_doubled_quotes(self):
        self.assertEqual(parse_csv('"Said ""yes""",1\n'), [['Said "yes"', "1"]])

    def test_only_quotes(self):
        self.assertEqual(parse_csv('"",""""\n'), [["", '"']])

    def test_empty_fields(self):
        self.assertEqual(parse_csv("a,,\n"), [["a", "", ""]])

    def test_unfinished_quote_is_an_error(self):
        with self.assertRaises(CsvError):
            parse_csv('a,"x\ny')

    def test_sample_file(self):
        with open("contacts.csv", newline="") as file:
            contacts = import_contacts(file.read())
        self.assertEqual([c["name"] for c in contacts], ["Ada", "Bo"])
        self.assertEqual(contacts[1]["note"], 'Said "yes"')

    def test_no_final_line_break(self):
        self.assertEqual(parse_csv("a,b\n1,2"), [["a", "b"], ["1", "2"]])
