# Cross-sectional momentum on the Robinhood Stock Token universe (underlying stocks, Yahoo daily, 5y).
# Monthly rebalance, equal-weight top quintile; overnight/intraday decomposition (Lou, Polk & Skouras 2019).
# WARNING: the universe is today's token list (survivorship + selection bias); read results as relative, not absolute.
import json, glob, os, sys, math, statistics as st, datetime
from zoneinfo import ZoneInfo

S = sys.argv[1]; ny = ZoneInfo('America/New_York')
ETFS = {'BND','EWT','EWY','GLD','INDA','QQQ','SCHD','SGOV','SHY','SLV','SMH','SOXX','SPMO','SPY','USO','VTI','XLK'}
data = {}
for f in glob.glob(f'{S}/yfd/*.json'):
    sym = os.path.basename(f)[:-5]
    r = json.load(open(f))['chart']['result'][0]
    q = r['indicators']['quote'][0]; adj = r['indicators'].get('adjclose', [{}])[0].get('adjclose')
    if not adj: continue
    rows = {}
    for t, o, c, a in zip(r['timestamp'], q['open'], q['close'], adj):
        if None in (o, c, a) or c <= 0 or o <= 0: continue
        d = datetime.datetime.fromtimestamp(t, ny).date()
        k = a / c
        rows[d] = (o * k, a)            # adjusted open, adjusted close
    if len(rows) > 300: data[sym] = rows

cal = sorted(data['SPY'])
month_ends = [d for i, d in enumerate(cal) if i + 1 == len(cal) or cal[i + 1].month != d.month]
idx = {d: i for i, d in enumerate(cal)}

def px(sym, d):
    return data[sym].get(d, (None, None))[1]

def ma(sym, d, n):
    i = idx[d]; v = [data[sym][x][1] for x in cal[max(0, i - n + 1):i + 1] if x in data[sym]]
    return st.mean(v) if len(v) >= n * 0.9 else None

def period_split(sym, a, b):
    """log overnight and intraday return for sym over trading days (a, b]."""
    on = intra = 0.0; prev = data[sym].get(a)
    for d in cal[idx[a] + 1: idx[b] + 1]:
        cur = data[sym].get(d)
        if cur and prev:
            on += math.log(cur[0] / prev[1]); intra += math.log(cur[1] / cur[0])
        if cur: prev = cur
    return on, intra

def run(lookback=12, skip=1, universe='stocks', regime=False, quint=5, cost=0.003):
    res = []; prev_hold = set()
    for m in range(lookback, len(month_ends) - 1):
        t, t_start, t_skip, t_next = month_ends[m], month_ends[m - lookback], month_ends[m - skip], month_ends[m + 1]
        pool = [s for s in data if (s in ETFS) == (universe == 'etfs')]
        scores = []
        for s in pool:
            a, b, c, n = px(s, t_start), px(s, t_skip), px(s, t), px(s, t_next)
            if None in (a, b, c, n): continue
            scores.append((b / a - 1, s, n / c - 1))
        if len(scores) < 10: continue
        scores.sort(reverse=True)
        k = max(1, len(scores) // quint)
        top = scores[:k]; bottom = scores[-k:]
        risk_on = True
        if regime:
            m200 = ma('SPY', t, 200); risk_on = m200 is not None and px('SPY', t) > m200
        hold = {s for _, s, _ in top} if risk_on else set()
        turnover = (len(hold ^ prev_hold) / max(1, len(hold | prev_hold))) if (hold or prev_hold) else 0
        prev_hold = hold
        top_ret = st.mean(r for _, _, r in top) if risk_on else 0.0
        usplit = [period_split(s, t, t_next) for _, s, _ in scores]
        on = intra = 0.0
        if risk_on:
            splits = [period_split(s, t, t_next) for _, s, _ in top]
            on = st.mean(x for x, _ in splits); intra = st.mean(y for _, y in splits)
        res.append(dict(month=str(t_next), top=top_ret - turnover * cost, top_gross=top_ret,
                        bottom=st.mean(r for _, _, r in bottom), univ=st.mean(r for _, _, r in scores),
                        on=on, intra=intra, turnover=turnover, n=len(scores), names=sorted(hold),
                        u_on=st.mean(x for x, _ in usplit), u_intra=st.mean(y for _, y in usplit)))
    return res

def stats(label, res, key):
    v = [r[key] for r in res]; eq = 1; peak = 1; mdd = 0
    for x in v:
        eq *= 1 + x; peak = max(peak, eq); mdd = min(mdd, eq / peak - 1)
    ann = eq ** (12 / len(v)) - 1; vol = st.pstdev(v) * math.sqrt(12)
    print(f'  {label:34} CAGR {ann*100:6.1f}%  vol {vol*100:5.1f}%  Sharpe(0rf) {(st.mean(v)*12)/vol if vol else 0:4.2f}  maxDD {mdd*100:6.1f}%  months {len(v)}')

print(f'universe: {len(data)} tickers with >300 days; {month_ends[0]} .. {month_ends[-1]}')
for lb in (12, 6, 3):
    res = run(lookback=lb)
    print(f'--- stocks, {lb}-1 month momentum, top quintile, monthly, 0.30% per unit turnover ---')
    stats('top quintile (net)', res, 'top'); stats('equal-weight universe', res, 'univ'); stats('bottom quintile', res, 'bottom')
    beat = sum(r['top_gross'] > r['univ'] for r in res)
    print(f'  top beat universe {beat}/{len(res)} months; mean turnover {st.mean(r["turnover"] for r in res)*100:.0f}%; '
          f'log return split top: overnight {sum(r["on"] for r in res)*100:+.0f}% intraday {sum(r["intra"] for r in res)*100:+.0f}% | universe: overnight {sum(r["u_on"] for r in res)*100:+.0f}% intraday {sum(r["u_intra"] for r in res)*100:+.0f}%')
res = run(lookback=12, regime=True)
print('--- stocks, 12-1 momentum + SPY>200dma regime filter (cash otherwise) ---')
stats('top quintile + regime (net)', res, 'top')
print(f'  months in cash: {sum(1 for r in res if not r["names"])}/{len(res)}')
res = run(lookback=12, universe='etfs', quint=3)
print('--- ETFs only, 12-1 momentum, top third ---')
stats('top third (net)', res, 'top'); stats('equal-weight ETFs', res, 'univ')
# yearly breakdown for 12-1 stocks
res = run(lookback=12)
print('--- 12-1 stocks by calendar year: top(net) vs universe ---')
yrs = sorted({r['month'][:4] for r in res})
for y in yrs:
    rr = [r for r in res if r['month'][:4] == y]
    a = math.prod(1 + r['top'] for r in rr) - 1; b = math.prod(1 + r['univ'] for r in rr) - 1
    print(f'  {y}: top {a*100:+6.1f}%  universe {b*100:+6.1f}%  ({len(rr)} months)')
json.dump(res, open(f'{S}/momentum_12_1.json', 'w'), default=str)
