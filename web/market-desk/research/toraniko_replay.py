#!/usr/bin/env python3
"""Build a limited retrospective Toraniko replay from local adjusted closes."""
import argparse
import json
import math
import os
import tempfile
from datetime import date
from pathlib import Path

import numpy as np
import polars as pl
from toraniko.model import estimate_factor_returns


def build(prices, snapshot):
    source = json.loads(Path(prices).read_text())
    current = json.loads(Path(snapshot).read_text())
    sectors = current['symbol_sectors']
    sessions = sorted(source['rows'], key=lambda row: row['as_of'])
    if len(sessions) < 7 or len({r['as_of'] for r in sessions}) != len(sessions):
        raise ValueError('Need at least seven distinct price sessions')
    for row in sessions:
        date.fromisoformat(row['as_of'])
    names = sorted({str(v) for v in sectors.values() if v})
    if len(names) < 2:
        raise ValueError('Need at least two sectors')
    factors, stocks = [], []
    for i in range(6, len(sessions)):
        today, previous, past = sessions[i], sessions[i-1], sessions[i-6]
        data = []
        for symbol in sorted(set(today['prices']) & set(previous['prices']) & set(past['prices']) & set(sectors)):
            history = [row['prices'].get(symbol) for row in sessions[i-6:i+1]]
            if not all(isinstance(v, (int, float)) and math.isfinite(v) and v > 0 for v in history):
                continue
            data.append({'date': today['as_of'], 'symbol': symbol, 'asset_returns': 100*(history[-1]/history[-2]-1), 'momentum': history[-2]/history[0]-1, 'sector': sectors[symbol]})
        if len(data) < max(40, len(names)+2):
            raise ValueError(f"Insufficient stocks on {today['as_of']}: {len(data)}")
        base = pl.DataFrame(data)
        momentum = base['momentum'].to_numpy()
        scale = float(np.std(momentum))
        if not math.isfinite(scale) or scale == 0:
            raise ValueError('Momentum has zero cross-sectional variance')
        exposure = (momentum - float(np.mean(momentum))) / scale
        sector_df = base.select('date', 'symbol', 'sector').with_columns(*[(pl.col('sector') == sector).cast(pl.Float64).alias(sector) for sector in names]).drop('sector')
        styles = base.select('date','symbol').with_columns(pl.Series('MOM5', exposure))
        weights = base.select('date','symbol').with_columns(pl.lit(1.0).alias('market_cap'))
        factor, residual = estimate_factor_returns(base.select('date','symbol','asset_returns'), weights, sector_df, styles, winsor_factor=None, residualize_styles=True)
        f = factor.row(0, named=True)
        e = residual.row(0, named=True)
        stock_rows = [{'date': today['as_of'], 'symbol': r['symbol'], 'sector': r['sector'], 'return_pct': r['asset_returns'], 'fitted_return_pct': r['asset_returns'] - e[r['symbol']], 'residual_pct': e[r['symbol']], 'momentum_score': float(score)} for r, score in zip(data, exposure)]
        if any(not math.isfinite(v) for row in stock_rows for v in [row['return_pct'], row['fitted_return_pct'], row['residual_pct'], row['momentum_score']]):
            raise ValueError('Non-finite model output')
        stocks.extend(stock_rows)
        factors.append({'date':today['as_of'], 'sample_size':len(data), 'market_pct':f['market'], 'momentum_pct':f['MOM5'], 'sector_returns_pct':{name:f[name] for name in names}})
    return {'schema':'toraniko-short-replay-v1', 'source':'THELMA cached Yahoo adjusted closes and later THELMA sector snapshot', 'price_from':sessions[0]['as_of'], 'price_to':sessions[-1]['as_of'], 'sector_snapshot_as_of':current['as_of'], 'price_sessions':len(sessions), 'model_sessions':len(factors), 'stock_rows':len(stocks), 'assumptions':'Retrospective research fit: sector labels and the set of available stocks come from a later snapshot and are not point-in-time. Equal weights are used because historical market caps are unavailable. MOM5 uses the five completed price intervals before each return. No fundamentals, value or size factor; not the 3,000-stock replay or a tradable backtest.', 'factors':factors, 'stocks':stocks}


def main():
    p=argparse.ArgumentParser();p.add_argument('--prices',required=True);p.add_argument('--snapshot',required=True);p.add_argument('--output',required=True);a=p.parse_args()
    result=build(a.prices,a.snapshot);target=Path(a.output);target.parent.mkdir(parents=True,exist_ok=True)
    fd,tmp=tempfile.mkstemp(dir=target.parent,prefix='.toraniko-replay-')
    try:
        with os.fdopen(fd,'w') as f: json.dump(result,f,allow_nan=False,separators=(',',':'))
        os.replace(tmp,target)
    finally:
        if os.path.exists(tmp): os.unlink(tmp)
    print(json.dumps({k:result[k] for k in ('price_from','price_to','price_sessions','model_sessions','stock_rows','sector_snapshot_as_of')}))

if __name__=='__main__': main()
