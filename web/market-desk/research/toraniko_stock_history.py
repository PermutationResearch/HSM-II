#!/usr/bin/env python3
"""Read a bounded subset of the audited, retrospective S&P price candidate."""
import argparse
import datetime as dt
import hashlib
import json
import math
from pathlib import Path
import polars as pl


def read_history(root, symbol, start, end, limit):
    root=Path(root)
    manifest=json.loads((root/'manifest.json').read_text())
    audit=json.loads((root/'audit.json').read_text())
    if audit.get('backtest_ready') is not False:
        raise ValueError('Historical source audit is missing or unsupported')
    for name in ('prices.parquet','membership_intervals.parquet','no_trade_days.csv'):
        asset=next((a for a in manifest['assets'] if a['name']==name),None)
        if not asset: raise ValueError('Historical source manifest is incomplete')
        with (root/name).open('rb') as f: actual=hashlib.file_digest(f,'sha256').hexdigest()
        if actual!=asset['sha256']: raise ValueError('Historical source checksum mismatch: '+name)
    lo,hi=dt.datetime.fromisoformat(start),dt.datetime.fromisoformat(end)
    p=(pl.scan_parquet(root/'prices.parquet').filter((pl.col('ticker')==symbol)&(pl.col('date')>=lo)&(pl.col('date')<=hi))
       .select('date','ticker','close','adj_close','volume','source'))
    m=pl.scan_parquet(root/'membership_intervals.parquet').filter(pl.col('ticker')==symbol)
    rows=(p.join(m,on='ticker',how='inner').filter((pl.col('date')>=pl.col('start'))&(pl.col('end').is_null()|(pl.col('date')<pl.col('end'))))
          .select('date','ticker','close','adj_close','volume','source').sort('date').collect(engine='streaming'))
    if rows.select(pl.struct(['date','ticker']).n_unique()).item()!=rows.height:
        raise ValueError('Duplicate stock dates in historical source')
    flags=pl.read_csv(root/'no_trade_days.csv',try_parse_dates=True).filter(pl.col('ticker')==symbol)
    no_trade={str(day) for day in flags['date'].to_list()}
    result=[]
    for row in rows.tail(limit).iter_rows(named=True):
        day=row['date'].date().isoformat()
        adjusted = row['adj_close']
        if adjusted is None or not math.isfinite(adjusted) or adjusted <= 0:
            raise ValueError('Invalid adjusted close in historical source')
        clean = lambda value: value if value is not None and math.isfinite(value) else None
        result.append({'date':day,'close':clean(row['close']),'adjusted_close':adjusted,'volume':clean(row['volume']),'source':row['source'],'no_trade_flag':day in no_trade})
    return {'kind':'toraniko_stock_history_candidate','source':'Community S&P 500 historical dataset; pinned local snapshot','symbol':symbol,'from':start,'to':end,'rows':result,'total_matching':rows.height,'truncated':rows.height>len(result),'backtest_ready':False,'snapshot_sha256':next(a['sha256'] for a in manifest['assets'] if a['name']=='prices.parquet'),'note':'Exploratory historical member-day prices from a current revised snapshot. Membership has effective dates but no publication or observation timestamps; historical sector and market-cap data are absent. Close adjustment conventions differ by source. Flagged no-trade dates are not executable fills. Not verified point-in-time data and not ready for a trading backtest.'}


def main():
    p=argparse.ArgumentParser();p.add_argument('--root',required=True);p.add_argument('--symbol',required=True);p.add_argument('--from',dest='start',required=True);p.add_argument('--to',dest='end',required=True);p.add_argument('--limit',type=int,required=True);a=p.parse_args()
    print(json.dumps(read_history(a.root,a.symbol,a.start,a.end,a.limit),allow_nan=False,separators=(',',':')))

if __name__=='__main__':main()
