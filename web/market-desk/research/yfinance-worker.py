"""Read-only JSON-lines worker. One Python import and shared yfinance session per app process."""
import concurrent.futures
import importlib.metadata
import json
import math
import os
import sys
import time

PROTOCOL = sys.stdout
sys.stdout = sys.stderr
os.umask(0o077)
BOOT = time.perf_counter()
import yfinance as yf  # noqa: E402

yf.set_tz_cache_location(sys.argv[1])
VERSION = importlib.metadata.version('yfinance')
IMPORT_MS = round((time.perf_counter() - BOOT) * 1000, 2)


def finite(value):
    try:
        result = float(value)
        return result if math.isfinite(result) else None
    except (ValueError, TypeError):
        return None


def read_symbol(symbol, args):
    ticker = yf.Ticker(symbol)
    frame = ticker.history(start=args['start'], end=args['end'], interval=args['interval'],
                           auto_adjust=False, actions=False, raise_errors=True, timeout=10)
    if frame.empty:
        raise ValueError('Yahoo returned no bars for this symbol/window')
    # yfinance 0.2.65's public metadata getter may fetch an extra 5-day hourly chart
    # with a 30-second timeout. Read the metadata already returned with this history.
    # If a later library changes this field, retain bars and mark quote metadata unknown.
    metadata = getattr(getattr(ticker, '_price_history', None), '_history_metadata', None) or {}
    rows = []
    for stamp, row in frame.iterrows():
        if finite(row.get('Close')) is not None:
            rows.append(dict(time=int(stamp.timestamp()), open=finite(row.get('Open')),
                             high=finite(row.get('High')), low=finite(row.get('Low')),
                             close=finite(row.get('Close')), adj_close=finite(row.get('Adj Close')),
                             volume=finite(row.get('Volume'))))
    return dict(symbol=symbol, currency=metadata.get('currency'),
                exchange=metadata.get('fullExchangeName') or metadata.get('exchangeName'),
                timezone=metadata.get('exchangeTimezoneName'),
                last_price=finite(metadata.get('regularMarketPrice')),
                source_as_of=finite(metadata.get('regularMarketTime')), rows=rows,
                observed_at=int(time.time()))


def run(args):
    started = time.perf_counter()
    rows, errors = [], []
    with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
        futures = {pool.submit(read_symbol, s, args): s for s in args['symbols']}
        for future in concurrent.futures.as_completed(futures):
            try:
                rows.append(future.result())
            except Exception as error:  # Preserve per-symbol failure instead of discarding other symbols.
                errors.append(dict(symbol=futures[future], error=type(error).__name__,
                                   message=str(error)[:300]))
    rows.sort(key=lambda row: row['symbol'])
    return dict(kind='yfinance_market_data', source='Yahoo Finance via yfinance',
                library_version=VERSION, observed_at=int(time.time()), interval=args['interval'],
                start=args['start'], end_exclusive=args['end'], rows=rows, errors=errors,
                partial=bool(errors), timing_ms=dict(import_once=IMPORT_MS, batch=round((time.perf_counter() - started) * 1000, 2)),
                units=dict(prices='per-symbol currency', volume='shares or provider units',
                                                time='Unix seconds'),
                note='Unofficial Yahoo data for personal research. OHLC is split-adjusted; adj_close also '
                     'includes dividends (auto_adjust=False). Current-vintage history may be revised. '
                     'Quote timestamps are provider times, not guaranteed live exchange data. '
                     'Date windows use exchange sessions; end is exclusive. Not a point-in-time archive.')


for line in sys.stdin:
    request_id = None
    try:
        request = json.loads(line)
        request_id = request['id']
        result = dict(id=request_id, result=run(request['args']))
    except Exception as error:
        result = dict(id=request_id, error=type(error).__name__)
    PROTOCOL.write(json.dumps(result, allow_nan=False, separators=(',', ':')) + '\n')
    PROTOCOL.flush()
