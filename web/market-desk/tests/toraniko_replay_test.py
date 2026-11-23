import importlib.util
import json
import tempfile
import unittest
import numpy as np
from pathlib import Path

spec=importlib.util.spec_from_file_location('toraniko_replay',Path(__file__).parent.parent/'research'/'toraniko_replay.py')
module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module)

class ReplayTest(unittest.TestCase):
    def test_future_prices_do_not_change_earlier_fits_and_returns_reconcile(self):
        symbols=[f'S{i:03}' for i in range(60)]
        rows=[{'as_of':f'2026-06-{day+1:02}', 'prices':{s:100+(i%9)*2+day*(i%5+1)+day*day*(i%7+1)/70 for i,s in enumerate(symbols)}} for day in range(9)]
        with tempfile.TemporaryDirectory() as temp:
            prices=Path(temp)/'prices.json';snapshot=Path(temp)/'snapshot.json'
            prices.write_text(json.dumps({'rows':rows}));snapshot.write_text(json.dumps({'as_of':'2026-11-13','symbol_sectors':{s:f'Sector_{i%3}' for i,s in enumerate(symbols)}}))
            result=module.build(prices,snapshot)
            self.assertEqual(result['model_sessions'],3)
            self.assertEqual(result['stock_rows'],180)
            raw=np.array([rows[5]['prices'][s]/rows[0]['prices'][s]-1 for s in symbols]); expected=(raw-raw.mean())/raw.std()
            self.assertAlmostEqual(result['stocks'][0]['momentum_score'],float(expected[0]),places=10)
            for row in result['stocks']:
                self.assertAlmostEqual(row['return_pct'],row['fitted_return_pct']+row['residual_pct'],places=10)
            rows[-1]['prices']['S001']*=2
            prices.write_text(json.dumps({'rows':rows}))
            altered=module.build(prices,snapshot)
            self.assertEqual(result['stocks'][:120],altered['stocks'][:120])
            self.assertNotEqual(result['stocks'][-59]['return_pct'],altered['stocks'][-59]['return_pct'])

if __name__=='__main__':unittest.main()
