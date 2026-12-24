import unittest

from invoicing.invoice import split_invoice
from invoicing.split import split_amount


class SplitTest(unittest.TestCase):
    def test_even_split(self):
        self.assertEqual(split_amount(1000, [1, 1]), [500, 500])

    def test_weights(self):
        self.assertEqual(split_amount(1000, [3, 1]), [750, 250])

    def test_bad_weights(self):
        for weights in ([], [0, 0], [1, -1]):
            with self.assertRaises(ValueError):
                split_amount(100, weights)

    def test_invoice(self):
        invoice = {"lines": [{"text": "Paper", "cents": 1000}], "tax": 200}
        parts = split_invoice(invoice, {"ops": 1, "sales": 1})
        self.assertEqual([p["total"] for p in parts], [600, 600])
