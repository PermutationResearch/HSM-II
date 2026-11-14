"""Test time-causal signal construction and the fail-closed input contract."""
import copy
import importlib.util
import unittest
from datetime import datetime, timedelta, timezone
from pathlib import Path

path = Path(__file__).resolve().parents[1] / 'research' / 'toraniko_pit_engine.py'
spec = importlib.util.spec_from_file_location('toraniko_pit_engine', path)
engine = importlib.util.module_from_spec(spec)
spec.loader.exec_module(engine)


def stamp(t):
    return t.isoformat().replace('+00:00', 'Z')


def fixture():
    base = datetime(2020, 1, 1, 21, tzinfo=timezone.utc)
    sessions = [stamp(base + timedelta(days=n)) for n in range(9)]
    bars, references = [], []
    for n in range(10):
        symbol = f'S{n:02}'
        references.append({'symbol': symbol, 'effective_at': stamp(base - timedelta(days=2)),
                           'known_at': stamp(base - timedelta(days=1)), 'member': True,
                           'sector': 'A' if n < 5 else 'B', 'market_cap': 100 + n})
        for day, close_at in enumerate(sessions):
            close = 100 + n + day * (1 + n * .17) + ((n * 7 + day * 3) % 11) * .11
            bars.append({'symbol': symbol, 'close_at': close_at,
                         'known_at': stamp(base + timedelta(days=day, minutes=1)),
                         'close': close, 'action_free': True})
    return {'sessions': sessions, 'bars': bars, 'references': references,
            'decision_at': stamp(base + timedelta(days=6, minutes=2)),
            'result_as_of': stamp(base + timedelta(days=8, minutes=2)), 'costs_bps': 5}


class PitStudyTest(unittest.TestCase):
    def test_signal_uses_only_predecision_revisions_and_executes_later(self):
        inputs = fixture()
        before = engine.study(**inputs)
        self.assertEqual(before['entry_close'], inputs['sessions'][7])
        self.assertEqual(before['exit_close'], inputs['sessions'][8])
        self.assertEqual(before['round_trip_cost'], .001)
        self.assertAlmostEqual(before['net_return'], before['gross_return'] - .001)
        self.assertFalse(before['backtest_ready'])
        revised = copy.deepcopy(inputs)
        future_bar = dict(revised['bars'][0], close=900,
                          known_at=stamp(datetime.fromisoformat(inputs['decision_at'].replace('Z', '+00:00')) + timedelta(hours=1)))
        revised['bars'].append(future_bar)
        revised['references'].append(dict(revised['references'][0], sector='C', known_at=future_bar['known_at']))
        after = engine.study(**revised)
        self.assertEqual(before['residuals'], after['residuals'])
        self.assertEqual(before['positions'], after['positions'])

    def test_missing_timestamps_and_actions_fail_closed(self):
        inputs = fixture()
        del inputs['bars'][0]['known_at']
        with self.assertRaisesRegex(ValueError, 'known_at'):
            engine.study(**inputs)
        inputs = fixture()
        del inputs['references'][0]['known_at']
        with self.assertRaisesRegex(ValueError, 'known_at'):
            engine.study(**inputs)
        inputs = fixture()
        inputs['bars'][0]['action_free'] = False
        with self.assertRaisesRegex(ValueError, 'Corporate action'):
            engine.study(**inputs)

    def test_decision_at_close_cannot_fill_at_that_same_close(self):
        inputs = fixture()
        inputs['decision_at'] = inputs['sessions'][7]
        with self.assertRaisesRegex(ValueError, 'strictly after'):
            engine.study(**inputs)

    def test_revision_known_at_decision_changes_signal_but_not_before(self):
        inputs = fixture()
        original = engine.study(**inputs)
        inputs['bars'].append(dict(inputs['bars'][6], close=inputs['bars'][6]['close'] * 1.2,
                                   known_at=inputs['decision_at']))
        revised = engine.study(**inputs)
        self.assertNotEqual(original['residuals'], revised['residuals'])


if __name__ == '__main__':
    unittest.main()
