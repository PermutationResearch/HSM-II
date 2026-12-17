import datetime as dt, hashlib, importlib.util, json, tempfile
from pathlib import Path
import polars as pl
spec=importlib.util.spec_from_file_location('stock_history',Path(__file__).resolve().parents[1]/'research'/'toraniko_stock_history.py')
m=importlib.util.module_from_spec(spec);spec.loader.exec_module(m)
with tempfile.TemporaryDirectory() as temp:
 root=Path(temp)
 pl.DataFrame({'ticker':['AAA']*3,'date':[dt.datetime(2020,1,d) for d in [2,3,4]],'close':[1.,2.,3.],'adj_close':[1.,2.,3.],'volume':[100.,100.,100.],'source':['test']*3}).write_parquet(root/'prices.parquet')
 pl.DataFrame({'ticker':['AAA'],'start':[dt.datetime(2020,1,2)],'end':[dt.datetime(2020,1,4)]}).write_parquet(root/'membership_intervals.parquet')
 (root/'no_trade_days.csv').write_text('ticker,date\nAAA,2020-01-03\n')
 assets=[{'name':n,'sha256':hashlib.sha256((root/n).read_bytes()).hexdigest()} for n in ['prices.parquet','membership_intervals.parquet','no_trade_days.csv']]
 (root/'manifest.json').write_text(json.dumps({'assets':assets}));(root/'audit.json').write_text('{"backtest_ready":false}')
 data=m.read_history(root,'AAA','2020-01-01','2020-01-05',10)
 assert [x['date'] for x in data['rows']]==['2020-01-02','2020-01-03']
 assert [x['no_trade_flag'] for x in data['rows']]==[False,True]
 assert data['backtest_ready'] is False
 (root/'no_trade_days.csv').write_text('ticker,date\n')
 try: m.read_history(root,'AAA','2020-01-01','2020-01-05',10)
 except ValueError as exc: assert 'checksum' in str(exc)
 else: raise AssertionError('Corrupt asset accepted')
print('Synthetic historical membership, no-trade flags and integrity checks passed')
