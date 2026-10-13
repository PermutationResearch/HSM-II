# Today's momentum screen over the Robinhood token universe + Thelma overlay + on-chain liquidity (GeckoTerminal).
import json, glob, os, sys, math, statistics as st, urllib.request, time
S = sys.argv[1]
ETFS = {'BND','EWT','EWY','GLD','INDA','QQQ','SCHD','SGOV','SHY','SLV','SMH','SOXX','SPMO','SPY','USO','VTI','XLK'}
assets = {a['tokenSymbol']: a for a in json.load(open(f'{S}/assets.json'))['assets']}
thelma = {r['symbol']: r for r in json.load(open(f'{S}/thelma/model-targets.json'))['model_targets']['rows']}
thelma['GOOGL'] = thelma.get('GOOG')
rows = []
for f in glob.glob(f'{S}/yfd/*.json'):
    sym = os.path.basename(f)[:-5]
    if sym in ETFS: continue
    r = json.load(open(f))['chart']['result'][0]
    adj = [x for x in r['indicators']['adjclose'][0]['adjclose'] if x]
    if len(adj) < 260: continue
    p = adj[-1]
    m12 = adj[-22] / adj[-253] - 1; m6 = adj[-22] / adj[-127] - 1; m1 = p / adj[-22] - 1
    ma200 = st.mean(adj[-200:])
    rets = [math.log(adj[i] / adj[i - 1]) for i in range(len(adj) - 60, len(adj))]
    vol = st.pstdev(rets) * math.sqrt(252)
    rows.append(dict(sym=sym, m12=m12, m6=m6, m1=m1, trend=p > ma200, vol=vol))
for key in ('m12', 'm6'):
    for i, r in enumerate(sorted(rows, key=lambda r: -r[key])): r[key + '_rank'] = i + 1
for r in rows: r['score'] = (r['m12_rank'] + r['m6_rank']) / 2
rows.sort(key=lambda r: r['score'])
n = len(rows); top = [r for r in rows if r['trend']][:15]
UA = {'accept': 'application/json', 'User-Agent': 'curl/8.7.1'}
for r in top:
    addr = assets[r['sym']]['deployments'][0]['contractAddress'].lower()
    try:
        d = json.load(urllib.request.urlopen(urllib.request.Request(
            f'https://api.geckoterminal.com/api/v2/networks/robinhood/tokens/{addr}', headers=UA), timeout=30))['data']['attributes']
        r['reserve'] = float(d.get('total_reserve_in_usd') or 0); r['vol24'] = float((d.get('volume_usd') or {}).get('h24') or 0)
    except Exception:
        r['reserve'] = r['vol24'] = None
    time.sleep(3)
print(f'{n} stocks ranked (12-1 and 6-1 momentum, Yahoo daily to {time.strftime("%Y-%m-%d")}); top 15 above their 200-day average:')
print(f"{'sym':6}{'12-1':>8}{'6-1':>8}{'1m':>7}{'vol':>6}  {'pool $ reserve':>14}{'24h DEX vol':>12}  Thelma (as of Sep 17)")
for r in top:
    t = thelma.get(r['sym'])
    tv = f"{t['verdict']}/{t['sizing_verdict']} exp {t['expected_return_pct']:+.1f}% [{t['constraint_summary'][:48]}]" if t else '-- not covered'
    res = f"{r['reserve']/1e6:10.2f}M" if r.get('reserve') is not None else '         n/a'
    v24 = f"{r['vol24']/1e6:8.2f}M" if r.get('vol24') is not None else '     n/a'
    print(f"{r['sym']:6}{r['m12']*100:+7.0f}%{r['m6']*100:+7.0f}%{r['m1']*100:+6.1f}%{r['vol']*100:5.0f}%  {res:>14}{v24:>12}  {tv}")
json.dump(top, open(f'{S}/screen_top.json', 'w'))
