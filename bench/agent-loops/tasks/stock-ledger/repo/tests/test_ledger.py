import unittest

from stock.ledger import Ledger


class LedgerTest(unittest.TestCase):
    def test_oldest_first(self):
        ledger = Ledger()
        ledger.receive("bolt", 10, 5)
        ledger.receive("bolt", 10, 7)
        self.assertEqual(ledger.ship("bolt", 12), 64)
        self.assertEqual((ledger.count("bolt"), ledger.value("bolt")), (8, 56))

    def test_give_back(self):
        ledger = Ledger()
        ledger.receive("bolt", 3, 5)
        ledger.ship("bolt", 3)
        ledger.give_back("bolt", 3)
        self.assertEqual(ledger.value("bolt"), 15)
