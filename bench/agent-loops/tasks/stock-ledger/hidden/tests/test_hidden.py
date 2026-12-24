import unittest

from stock.ledger import Ledger, OutOfStock


def ledger():
    made = Ledger()
    made.receive("bolt", 10, 5)
    made.receive("bolt", 10, 7)
    return made


class HiddenTest(unittest.TestCase):
    def test_refused_order_changes_nothing(self):
        stock = ledger()
        stock.ship("bolt", 5)
        with self.assertRaises(OutOfStock):
            stock.ship("bolt", 16)
        self.assertEqual((stock.count("bolt"), stock.value("bolt")), (15, 95))
        stock.give_back("bolt", 5)
        with self.assertRaises(ValueError):
            stock.give_back("bolt", 1)

    def test_part_of_an_order_comes_back(self):
        stock = ledger()
        stock.ship("bolt", 12)
        stock.give_back("bolt", 5)
        self.assertEqual((stock.count("bolt"), stock.value("bolt")), (13, 85))
        self.assertEqual(stock.ship("bolt", 4), 22)
        stock.give_back("bolt", 11)
        self.assertEqual((stock.count("bolt"), stock.value("bolt")), (20, 120))

    def test_returned_pieces_go_out_first(self):
        stock = ledger()
        stock.ship("bolt", 3)
        stock.give_back("bolt", 2)
        self.assertEqual(stock.ship("bolt", 9), 45)

    def test_too_many_given_back(self):
        stock = ledger()
        stock.ship("bolt", 4)
        with self.assertRaises(ValueError):
            stock.give_back("bolt", 5)
        self.assertEqual(stock.count("bolt"), 16)
        with self.assertRaises(ValueError):
            stock.give_back("nut", 1)

    def test_unknown_and_empty_items_are_not_listed(self):
        stock = ledger()
        self.assertEqual((stock.count("nut"), stock.value("nut")), (0, 0))
        with self.assertRaises(OutOfStock):
            stock.ship("nut", 1)
        self.assertEqual(stock.items(), ["bolt"])
        stock.ship("bolt", 20)
        self.assertEqual(stock.items(), [])

    def test_counts_are_checked(self):
        stock = ledger()
        stock.ship("bolt", 2)
        for count in (0, -1, 1.5):
            for call in (lambda: stock.receive("bolt", count, 5), lambda: stock.ship("bolt", count), lambda: stock.give_back("bolt", count)):
                with self.assertRaises(ValueError):
                    call()
        self.assertEqual(stock.count("bolt"), 18)
