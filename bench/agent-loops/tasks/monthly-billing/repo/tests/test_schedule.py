import unittest
from datetime import date

from billing.schedule import charge_dates, next_charge


class ScheduleTest(unittest.TestCase):
    def test_mid_month(self):
        self.assertEqual(charge_dates(date(2025, 11, 15), 2), [date(2025, 12, 15), date(2026, 1, 15)])

    def test_short_month(self):
        self.assertEqual(charge_dates(date(2025, 1, 31), 1), [date(2025, 2, 28)])

    def test_next_charge(self):
        self.assertEqual(next_charge(date(2025, 1, 10), date(2025, 3, 10)), date(2025, 4, 10))
