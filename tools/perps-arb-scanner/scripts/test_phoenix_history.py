import importlib.util
import json
from pathlib import Path
import sys
import sqlite3
import tempfile
import unittest

spec = importlib.util.spec_from_file_location('exporter', Path(__file__).with_name('export-phoenix-history.py'))
exporter = importlib.util.module_from_spec(spec)
spec.loader.exec_module(exporter)


class ExportTests(unittest.TestCase):
    def test_activity_query_excludes_failed_attempts_and_keeps_decode_coverage(self):
        connection = sqlite3.connect(':memory:')
        connection.row_factory = sqlite3.Row
        for table in ('fills', 'funding_events', 'decoded_transactions', 'decode_errors'):
            connection.execute(f'CREATE TABLE {table}(asset_symbol TEXT, status TEXT, committed BOOLEAN, slot BIGINT, block_time BIGINT)')
        connection.executemany('INSERT INTO fills VALUES (?, ?, ?, ?, ?)', [
            ('SOL', None, True, 10, 100), ('SOL', None, True, 12, 120),
            ('SOL', None, False, 99, 990)])
        connection.execute("INSERT INTO funding_events VALUES ('SOL', NULL, 1, 11, 110)")
        connection.execute("INSERT INTO decoded_transactions VALUES (NULL, 'quarantined', 1, 13, 130)")
        connection.execute("INSERT INTO decode_errors VALUES (NULL, NULL, NULL, 13, 130)")
        rows = [dict(row) for row in connection.execute(exporter.SQL)]
        fills = next(row for row in rows if row['kind'] == 'fills')
        self.assertEqual((fills['count'], fills['first_slot'], fills['last_slot']), ('2', 10, 12))
        self.assertEqual(next(row for row in rows if row['kind'] == 'funding_payments')['count'], '1')
        self.assertEqual(next(row for row in rows if row['kind'] == 'decode_status')['label'], 'quarantined')
        self.assertEqual(next(row for row in rows if row['kind'] == 'decode_errors')['count'], '1')
        connection.close()

    def test_cli_export_preserves_counts_and_keeps_last_good_snapshot_on_failure(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            decoder = root / 'decoder.py'
            decoder.write_text("import json,sys\nassert sys.argv[1:3] == ['query','--sql']\nassert 'WHERE committed = true' in sys.argv[3]\nprint(json.dumps({'catalogAt':'old','decoderVersion':'fixture','acceptance':'pending','rows':[{'kind':'fills','label':'SOL','count':'9007199254740993','first_slot':'1','last_slot':'2','first_block_time':None,'last_block_time':None}]}))\n")
            output = root / 'history.json'
            exporter.export([sys.executable, str(decoder)], output)
            data = json.loads(output.read_text())
            self.assertEqual(data['rows'][0]['count'], '9007199254740993')
            self.assertEqual(data['rows'][0]['last_slot'], 2)
            self.assertIsNone(data['rows'][0]['last_block_time'])
            self.assertEqual(data['catalog_at'], 'old')
            original = output.read_bytes()
            decoder.write_text("print('{invalid')")
            with self.assertRaises(json.JSONDecodeError):
                exporter.export([sys.executable, str(decoder)], output)
            self.assertEqual(output.read_bytes(), original)


if __name__ == '__main__':
    unittest.main()
