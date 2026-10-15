# Backtest: after-hours drop below the 4pm close -> equal-dollar DCA over post-market + pre-market hourly
# bar closes -> sell at the next regular open. Yahoo hourly bars with includePrePost (no 20:00-04:00 data).
import json, glob, datetime, statistics as st, sys, os
from zoneinfo import ZoneInfo

S = sys.argv[1]; ny = ZoneInfo('America/New_York')
POST = (960, 1020, 1080, 1140)          # 16:00..19:00 bar starts (minutes after midnight ET)
PRE = tuple(range(240, 570, 60))        # 04:00..09:00

def clean(path):
    """Mask isolated bad prints: >4% from both neighbours while the neighbours agree within 2%."""
    keep = [True] * len(path)
    for i in range(1, len(path) - 1):
        a, b, c = path[i - 1], path[i], path[i + 1]
        if abs(b / a - 1) > 0.04 and abs(b / c - 1) > 0.04 and abs(a / c - 1) < 0.02:
            keep[i] = False
    return keep

nights, masked = [], 0
for f in sorted(glob.glob(f'{S}/yf/*.json')):
    sym = os.path.basename(f)[:-5]
    if sym.startswith('fut_'): continue      # futures files feed reopen_lead.py only
    r = json.load(open(f))['chart']['result'][0]; q = r['indicators']['quote'][0]
    days = {}
    for i, t in enumerate(r['timestamp']):
        o, c = q['open'][i], q['close'][i]
        if o is None or c is None: continue
        dt = datetime.datetime.fromtimestamp(t, ny)
        days.setdefault(dt.date(), {})[dt.hour * 60 + dt.minute] = (o, c)
    ds = sorted(days)
    for a, b in zip(ds, ds[1:]):
        A, B = days[a], days[b]
        if 930 not in A or 570 not in B: continue
        close = A[930][1]                                   # 15:30 bar close = 4pm close
        post = [A[m][1] for m in POST if m in A]
        pre = [B[m][1] for m in PRE if m in B]
        if len(post) < 2 or len(pre) < 2: continue
        open_ = B[570][0]
        path = [close] + post + pre + [open_]
        keep = clean(path)
        masked += keep.count(False)
        n_post = len(post)
        pre = [p for p, k in zip(pre, keep[1 + n_post:1 + n_post + len(pre)]) if k]
        post = [p for p, k in zip(post, keep[1:1 + n_post]) if k]
        if len(post) < 2 or len(pre) < 1: continue
        buys = post + pre
        regular_closes = [B[m][1] for m in sorted(B) if 570 <= m < 960]
        next_close = regular_closes[-1] if regular_closes else None
        avg = len(buys) / sum(1 / p for p in buys)          # equal-dollar DCA average price
        gap1, gap2 = post[0] / close - 1, post[1] / close - 1
        nights.append(dict(sym=sym, date=str(a), weekend=(b - a).days > 1, gap=max(gap1, gap2),  # drop must persist 2 bars
                           close=close, first=post[0], avg=avg, open=open_, next_close=next_close,
                           dca_to_open=open_ / avg - 1, single_to_open=open_ / post[1] - 1,
                           dca_to_close=(next_close / avg - 1) if next_close else None,
                           gap_filled=open_ >= close, continued=open_ < post[1]))

json.dump(nights, open(f'{S}/nights.json', 'w'))
pct = lambda x: f'{x * 100:+.2f}%'

def summarize(label, rows, key='dca_to_open', cost=0.003):
    rows = [r for r in rows if r[key] is not None]
    if not rows: print(f'{label:34} n=0'); return
    v = sorted(r[key] for r in rows); n = len(v); net = [x - cost for x in v]
    print(f"{label:34} n={n:5} mean={pct(st.mean(v))} median={pct(st.median(v))} win_net={sum(x > 0 for x in net) / n * 100:4.0f}% "
          f"mean_net={pct(st.mean(net))} p5={pct(v[int(.05 * n)])} worst={pct(v[0])} <=-3%:{sum(x <= -.03 for x in v) / n * 100:4.1f}% "
          f"gap_filled={sum(r['gap_filled'] for r in rows) / n * 100:3.0f}% kept_falling={sum(r['continued'] for r in rows) / n * 100:3.0f}%")

syms = sorted({x['sym'] for x in nights}); dates = sorted({x['date'] for x in nights})
print(f'{len(nights)} ticker-nights, {len(syms)} tickers, {dates[0]} .. {dates[-1]}; masked {masked} isolated bad prints')
print('--- DCA post+pre-market, sell at next 9:30 open; "net" subtracts 0.30% round trip ---')
summarize('ALL nights (no signal, baseline)', nights)
for th in (0.005, 0.01, 0.02, 0.03, 0.05, 0.08):
    summarize(f'after-hours drop >= {th * 100:.1f}%', [x for x in nights if x['gap'] <= -th])
print('--- weekday vs weekend (Fri close -> Mon open) ---')
for th in (0.01, 0.03):
    summarize(f'drop>={th * 100:.0f}% weekday', [x for x in nights if x['gap'] <= -th and not x['weekend']])
    summarize(f'drop>={th * 100:.0f}% weekend', [x for x in nights if x['gap'] <= -th and x['weekend']])
sig = [x for x in nights if x['gap'] <= -0.02]
print('--- variants for drop >= 2% ---')
summarize('single buy at 6pm, sell at open', sig, 'single_to_open')
summarize('DCA, hold to next 4pm close', sig, 'dca_to_close')
print('--- ETFs only (SPY QQQ GLD SLV USO) drop >= 1% ---')
summarize('ETF drop>=1%', [x for x in nights if x['gap'] <= -0.01 and x['sym'] in ('SPY', 'QQQ', 'GLD', 'SLV', 'USO')])
print('--- worst 6 outcomes, drop >= 2% ---')
for x in sorted(sig, key=lambda r: r['dca_to_open'])[:6]:
    print(f"  {x['sym']:5} {x['date']} gap {pct(x['gap'])} avg_entry {x['avg']:.2f} open {x['open']:.2f} -> {pct(x['dca_to_open'])}")
print('--- best 6 outcomes, drop >= 2% ---')
for x in sorted(sig, key=lambda r: -r['dca_to_open'])[:6]:
    print(f"  {x['sym']:5} {x['date']} close {x['close']:.2f} gap {pct(x['gap'])} avg_entry {x['avg']:.2f} open {x['open']:.2f} -> {pct(x['dca_to_open'])}")
