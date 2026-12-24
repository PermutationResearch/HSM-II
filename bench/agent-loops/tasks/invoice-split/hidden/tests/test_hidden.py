import random
import unittest
from fractions import Fraction

from invoicing.invoice import split_invoice
from invoicing.split import split_amount


class HiddenTest(unittest.TestCase):
    def test_equal_thirds(self):
        self.assertEqual(split_amount(10000, [1, 1, 1]), [3334, 3333, 3333])

    def test_credit_note_mirrors_invoice(self):
        self.assertEqual(split_amount(-10000, [1, 1, 1]), [-3334, -3333, -3333])

    def test_largest_lost_fraction_first(self):
        self.assertEqual(split_amount(100, [1, 2, 3]), [17, 33, 50])
        self.assertEqual(split_amount(5, [1, 4, 4]), [1, 2, 2])

    def test_zero_weight_gets_nothing(self):
        self.assertEqual(split_amount(101, [0, 1, 1]), [0, 51, 50])

    def test_large_amounts_are_exact(self):
        self.assertEqual(sum(split_amount(10**18 + 1, [1, 1, 1])), 10**18 + 1)

    def test_always_adds_up_and_stays_close(self):
        rng = random.Random(7)
        for _ in range(500):
            cents = rng.randint(-10**6, 10**6)
            weights = [rng.randint(0, 9) for _ in range(rng.randint(1, 6))] + [1]
            parts = split_amount(cents, weights)
            self.assertEqual(sum(parts), cents)
            for part, weight in zip(parts, weights):
                self.assertLess(abs(part - Fraction(cents * weight, sum(weights))), 1)

    def test_invoice_parts_agree_with_the_original_and_themselves(self):
        invoice = {"lines": [{"text": "a", "cents": 10000}, {"text": "b", "cents": 5000}], "tax": 1001}
        parts = split_invoice(invoice, {"x": 1, "y": 1, "z": 1})
        self.assertEqual(sum(p["tax"] for p in parts), 1001)
        self.assertEqual(sum(p["total"] for p in parts), 16001)
        for part in parts:
            self.assertEqual(part["total"], part["tax"] + sum(line["cents"] for line in part["lines"]))
