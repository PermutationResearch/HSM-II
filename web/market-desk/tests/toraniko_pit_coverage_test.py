"""As-of snapshot audit must not count rows from a future reference snapshot."""
import importlib.util
import unittest
from datetime import date, datetime
from pathlib import Path

import polars as pl

path = Path(__file__).resolve().parents[1] / 'research' / 'toraniko_pit_coverage.py'
spec = importlib.util.spec_from_file_location('toraniko_pit_coverage', path)
coverage = importlib.util.module_from_spec(spec)
spec.loader.exec_module(coverage)


class CoverageTest(unittest.TestCase):
    def test_future_snapshot_cannot_change_historical_coverage(self):
        members = pl.DataFrame({
            'ticker': ['AAA', 'BBB'],
            'start': [datetime(2020, 1, 1), datetime(2020, 1, 1)],
            'end': [datetime(2020, 1, 4), datetime(2020, 1, 5)],
        })
        earlier = pl.DataFrame({'Symbol': ['AAA', 'BBB'], 'GICS Sector': ['A', 'B'], 'CIK': ['1', '2']})
        later = pl.DataFrame({'Symbol': ['AAA'], 'GICS Sector': ['changed'], 'CIK': ['1']})
        asof = date(2020, 1, 4)
        before = coverage.audit_day(members, {date(2020, 1, 2): earlier}, asof)
        after = coverage.audit_day(members, {date(2020, 1, 2): earlier, date(2020, 1, 3): later}, asof)
        self.assertEqual(before, after)
        self.assertEqual(after['snapshot_date'], '2020-01-02')
        self.assertEqual(after['members'], 1, 'membership end date is exclusive')
        self.assertEqual(after['matched'], 1)

    def test_duplicate_snapshot_identities_are_rejected(self):
        members = pl.DataFrame({'ticker': ['AAA'], 'start': [datetime(2020, 1, 1)], 'end': [None]}, schema_overrides={'end': pl.Datetime})
        snapshot = pl.DataFrame({'Symbol': ['AAA', 'AAA'], 'GICS Sector': ['A', 'B'], 'CIK': ['1', '2']})
        with self.assertRaisesRegex(ValueError, 'Duplicate symbols'):
            coverage.audit_day(members, {date(2020, 1, 1): snapshot}, date(2020, 1, 4))


if __name__ == '__main__':
    unittest.main()
