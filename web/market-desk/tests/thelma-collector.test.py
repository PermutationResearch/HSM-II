import importlib.util
import json
import sys
import tempfile
import unittest
from datetime import datetime, timedelta, timezone
from pathlib import Path

path = Path(__file__).parents[1] / 'research' / 'thelma_outcomes.py'
sys.path.insert(0, str(Path.home() / 'alloiq-replica'))
spec = importlib.util.spec_from_file_location('thelma_outcomes', path)
collector = importlib.util.module_from_spec(spec)
spec.loader.exec_module(collector)


class CollectorTest(unittest.TestCase):
    def test_unmatched_fetched_bars_report_partial_without_writing(self):
        with tempfile.TemporaryDirectory() as temp:
            ledger, output = Path(temp) / 'ledger.json', Path(temp) / 'outcomes.json'
            ledger.write_text(json.dumps({'decisions': [{'decision_id': 'one', 'symbol': 'NVDA', 'decision_at': '2026-01-01T10:00:00Z'}]}))
            now = datetime(2026, 1, 4, tzinfo=timezone.utc)
            def fetch(symbol, received):
                return {'bar_date': '2026-01-02' if symbol == 'NVDA' else '2026-01-03',
                        'value': 100, 'observed_at': received.isoformat(), 'source': 'yfinance adjusted daily close'}
            result = collector.collect(ledger, output, now, fetch=fetch, min_free=0, clock=lambda: now)
            self.assertEqual(result['status'], 'partial')
            self.assertEqual(result['unprocessed_decisions'], 1)
            self.assertEqual(result['entries'], 0)
            self.assertFalse(output.exists())

    def test_missing_decision_identity_is_not_reported_as_a_healthy_empty_queue(self):
        with tempfile.TemporaryDirectory() as temp:
            ledger, output = Path(temp) / 'ledger.json', Path(temp) / 'outcomes.json'
            ledger.write_text(json.dumps({'decisions': [{'decision_id': 'old', 'symbol': 'NVDA', 'as_of': '2026-01-01'}]}))
            result = collector.collect(ledger, output, datetime(2026, 1, 3, tzinfo=timezone.utc), min_free=0)
            self.assertEqual(result['status'], 'no_eligible_decisions')
            self.assertEqual(result['invalid_identities'], 1)
            self.assertEqual(result['valid_identities'], 0)
            self.assertFalse(output.exists())

    def test_failed_symbols_do_not_block_later_symbols(self):
        with tempfile.TemporaryDirectory() as temp:
            ledger, output = Path(temp) / 'ledger.json', Path(temp) / 'outcomes.json'
            ledger.write_text(json.dumps({'decisions': [
                {'decision_id': f'd{i}', 'symbol': f'S{i:02}', 'decision_at': '2026-01-01T10:00:00Z'}
                for i in range(9)
            ]}))
            batches = []
            for hour in (0, 1):
                fetched = []
                def unavailable(symbol, now):
                    fetched.append(symbol)
                    return None
                now = datetime(2026, 1, 3, hour, tzinfo=timezone.utc)
                result = collector.collect(ledger, output, now, fetch=unavailable, min_free=0, clock=lambda: now)
                self.assertEqual(result['status'], 'partial')
                self.assertLessEqual(len(fetched), 9, 'eight symbols and the benchmark at most')
                batches.append(set(fetched) - {'SPY'})
            self.assertEqual(len(batches[0] | batches[1]), 9, 'later symbols get a chance on the next hourly retry even when earlier requests fail')

    def test_bounded_batch_reports_remaining_queue(self):
        with tempfile.TemporaryDirectory() as temp:
            ledger, output = Path(temp) / 'ledger.json', Path(temp) / 'outcomes.json'
            ledger.write_text(json.dumps({'decisions': [
                {'decision_id': f'd{i}', 'symbol': f'S{i:02}', 'decision_at': '2026-01-01T10:00:00Z'} for i in range(9)
            ]}))
            now = datetime(2026, 1, 3, tzinfo=timezone.utc)
            def fetch(symbol, received):
                return {'bar_date': '2026-01-02', 'value': 100, 'observed_at': received.isoformat(), 'source': 'yfinance adjusted daily close'}
            result = collector.collect(ledger, output, now, fetch=fetch, min_free=0, clock=lambda: now)
            self.assertEqual(result['status'], 'catching_up')
            self.assertEqual(result['remaining_symbols'], 1)

    def test_collection_accepts_actual_receipt_after_request_started(self):
        with tempfile.TemporaryDirectory() as temp:
            ledger, output = Path(temp) / 'ledger.json', Path(temp) / 'outcomes.json'
            ledger.write_text(json.dumps({'decisions': [{'decision_id': 'one', 'symbol': 'NVDA', 'decision_at': '2026-01-01T10:00:00Z'}]}))
            started = datetime(2026, 1, 3, tzinfo=timezone.utc)
            def fetch(symbol, now):
                return {'bar_date': '2026-01-02', 'value': 100, 'observed_at': (now + timedelta(seconds=1)).isoformat(), 'source': 'yfinance adjusted daily close'}
            result = collector.collect(ledger, output, started, fetch=fetch, min_free=0, clock=lambda: started + timedelta(seconds=2))
            self.assertEqual(result['entries'], 1, 'bar receipts after request start are eligible once collection finishes')

    def test_preserves_source_and_collects_only_timestamped_decisions(self):
        with tempfile.TemporaryDirectory() as temp:
            ledger, output = Path(temp) / 'ledger.json', Path(temp) / 'outcomes.json'
            original = {'decisions': [
                {'decision_id': 'one', 'symbol': 'NVDA', 'decision_at': '2026-01-01T10:00:00Z'},
                {'decision_id': 'old', 'symbol': 'OLD', 'as_of': '2026-01-01'},
            ]}
            ledger.write_text(json.dumps(original))
            fetched = []
            def fetch(symbol, now):
                fetched.append(symbol)
                return {'bar_date': '2026-01-02', 'value': 100 if symbol == 'NVDA' else 200,
                        'observed_at': now.isoformat().replace('+00:00', 'Z'), 'source': 'yfinance adjusted daily close'}
            result = collector.collect(ledger, output, datetime(2026, 1, 3, tzinfo=timezone.utc), fetch=fetch, min_free=0)
            self.assertEqual(set(fetched), {'NVDA', 'SPY'})
            self.assertEqual(result['entries'], 1)
            self.assertEqual(json.loads(ledger.read_text()), original)
            self.assertEqual(json.loads(output.read_text())['decisions'][0]['decision_id'], 'one')
            def mature(symbol, now):
                return {'bar_date': '2026-01-24', 'value': 110 if symbol == 'NVDA' else 210,
                        'observed_at': now.isoformat().replace('+00:00', 'Z'), 'source': 'yfinance adjusted daily close'}
            collector.collect(ledger, output, datetime(2026, 1, 25, tzinfo=timezone.utc), fetch=mature, min_free=0)
            outcome = json.loads(output.read_text())['decisions'][0]['outcome']
            self.assertAlmostEqual(outcome['return_pct'], 10)
            self.assertAlmostEqual(outcome['benchmark_return_pct'], 5)
            self.assertEqual(outcome['horizon_end'], '2026-01-25T00:00:00Z')
            self.assertEqual(json.loads(ledger.read_text()), original)


if __name__ == '__main__':
    unittest.main()
