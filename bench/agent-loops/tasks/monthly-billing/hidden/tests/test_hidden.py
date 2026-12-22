import unittest
from datetime import date

from billing.schedule import charge_dates, next_charge


class HiddenTest(unittest.TestCase):
    def test_returns_to_the_31st(self):
        self.assertEqual(
            charge_dates(date(2025, 1, 31), 4),
            [date(2025, 2, 28), date(2025, 3, 31), date(2025, 4, 30), date(2025, 5, 31)],
        )

    def test_leap_february(self):
        self.assertEqual(charge_dates(date(2024, 1, 31), 1), [date(2024, 2, 29)])
        self.assertEqual(charge_dates(date(2023, 12, 30), 2)[1], date(2024, 2, 29))

    def test_century_is_not_a_leap_year(self):
        self.assertEqual(charge_dates(date(2100, 1, 31), 1), [date(2100, 2, 28)])

    def test_yearly_from_leap_day(self):
        dates = charge_dates(date(2024, 2, 29), 4, months=12)
        self.assertEqual(dates, [date(2025, 2, 28), date(2026, 2, 28), date(2027, 2, 28), date(2028, 2, 29)])

    def test_next_charge_does_not_drift(self):
        self.assertEqual(next_charge(date(2025, 1, 31), date(2025, 3, 1)), date(2025, 3, 31))
        self.assertEqual(next_charge(date(2025, 1, 31), date(2025, 2, 28)), date(2025, 3, 31))

    def test_next_charge_is_never_the_signup_day(self):
        self.assertEqual(next_charge(date(2025, 5, 10), date(2025, 5, 1)), date(2025, 6, 10))

    def test_quarterly(self):
        self.assertEqual(
            charge_dates(date(2025, 8, 31), 3, months=3),
            [date(2025, 11, 30), date(2026, 2, 28), date(2026, 5, 31)],
        )
