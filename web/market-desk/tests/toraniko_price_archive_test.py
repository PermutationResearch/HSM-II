"""Historical archive availability, evidence integrity, and duplicate handling."""
import csv
import importlib.util
import io
import os
from pathlib import Path
import subprocess
import tarfile
import tempfile
import unittest
import zipfile

MODULE = Path(__file__).resolve().parents[1] / 'research' / 'toraniko_price_archive.py'
spec = importlib.util.spec_from_file_location('toraniko_price_archive', MODULE)
archive = importlib.util.module_from_spec(spec)
spec.loader.exec_module(archive)


def snapshot(day, close='100', duplicate=None):
    out = io.StringIO(newline='')
    writer = csv.DictWriter(out, fieldnames=['symbol', 'date', 'open', 'high', 'low', 'close', 'volume', 'adj_close'])
    writer.writeheader()
    row = {'symbol': 'AAA', 'date': day, 'open': '99', 'high': '101', 'low': '98', 'close': close, 'volume': '123', 'adj_close': close}
    writer.writerow(row)
    if duplicate is not None:
        writer.writerow({**row, 'close': duplicate})
    payload = out.getvalue().encode()
    buffer = io.BytesIO()
    with tarfile.open(fileobj=buffer, mode='w:gz') as tar:
        info = tarfile.TarInfo('prices.csv')
        info.size = len(payload)
        tar.addfile(info, io.BytesIO(payload))
    return buffer.getvalue()


class PriceArchiveTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.repo = self.root / 'history'
        self.repo.mkdir()
        subprocess.run(['git', 'init', '-q', str(self.repo)], check=True)
        (self.repo / '2017').mkdir()
        self.snapshots = {}
        self.add_day('20170110', '2017-01-11T12:03:19Z', '100')
        self.add_day('20170111', '2017-01-12T12:03:19Z', '110')
        self.zip = self.root / 'data.zip'
        self.write_zip()

    def add_day(self, stamp, when, close, duplicate=None):
        data = snapshot(f'{stamp[:4]}-{stamp[4:6]}-{stamp[6:]}', close, duplicate)
        path = f'2017/{stamp}.tar.gz'
        self.snapshots[path] = data
        (self.repo / path).write_bytes(data)
        subprocess.run(['git', '-C', str(self.repo), 'add', path], check=True)
        env = dict(os.environ, GIT_AUTHOR_DATE=when, GIT_COMMITTER_DATE=when)
        subprocess.run(['git', '-C', str(self.repo), '-c', 'user.name=Test', '-c', 'user.email=test@example.invalid', 'commit', '-qm', stamp], check=True, env=env)

    def write_zip(self):
        with zipfile.ZipFile(self.zip, 'w') as z:
            for path, data in self.snapshots.items():
                z.writestr(archive.ROOT + path, data)

    def read(self, **overrides):
        args = {'archive': self.zip, 'history': self.repo, 'symbols': ['AAA'], 'start': '2017-01-10',
                'end': '2017-01-12', 'known_before': '2017-01-11T13:00:00Z', 'limit': 100}
        return archive.read_archive(**{**args, **overrides})

    def test_cutoff_and_integrity_provenance(self):
        result = self.read()
        self.assertEqual([r['date'] for r in result['rows']], ['2017-01-10'])
        self.assertEqual(result['rows'][0]['recorded_at'], '2017-01-11T12:03:19Z')
        self.assertEqual(len(result['rows'][0]['blob']), 40)
        self.assertFalse(result['backtest_ready'])
        self.assertEqual(len(self.read(known_before='2017-01-13T00:00:00Z')['rows']), 2)
        self.assertEqual(self.read(known_before='2017-01-11T12:03:18Z')['rows'], [])
        self.assertTrue(self.read(known_before='2017-01-13T00:00:00Z', limit=1)['truncated'])

    def test_modified_snapshot_is_rejected(self):
        self.snapshots['2017/20170110.tar.gz'] = snapshot('2017-01-10', '999')
        self.write_zip()
        with self.assertRaisesRegex(ValueError, 'does not match Git blob'):
            self.read()

    def test_conflicting_duplicates_are_rejected(self):
        self.add_day('20170112', '2017-01-13T12:03:19Z', '100', duplicate='101')
        self.write_zip()
        with self.assertRaisesRegex(ValueError, 'Conflicting duplicate'):
            self.read(known_before='2017-01-14T00:00:00Z')

    def test_identical_duplicates_are_deduplicated(self):
        self.add_day('20170112', '2017-01-13T12:03:19Z', '100', duplicate='100')
        self.write_zip()
        result = self.read(known_before='2017-01-14T00:00:00Z')
        self.assertEqual(len(result['rows']), 3)

    def test_timezone_and_limit_are_required(self):
        with self.assertRaisesRegex(ValueError, 'timezone'):
            self.read(known_before='2017-01-11T13:00:00')
        with self.assertRaisesRegex(ValueError, 'Limit'):
            self.read(limit=501)


if __name__ == '__main__':
    unittest.main()
