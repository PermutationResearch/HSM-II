import json,datetime,statistics as st,sys
from zoneinfo import ZoneInfo
S=sys.argv[1]; ny=ZoneInfo('America/New_York')
def series(ts_close):  # sorted [(ts, close)]
    return sorted(ts_close)
def at(s,dt):  # last close with bar start + 15m <= dt
    t=dt.timestamp(); c=[x for x in s if x[0]+900<=t]
    return (c[-1][1], c[-1][0]) if c else (None,None)
fut={}
for t in ('ES=F','NQ=F','CL=F'):
    r=json.load(open(f'{S}/yf/fut_{t}.json'))['chart']['result'][0]; q=r['indicators']['quote'][0]
    fut[t]=series([(ts,c) for ts,c in zip(r['timestamp'],q['close']) if c is not None])
MAP={'NVDA':'NQ=F','META':'NQ=F','AMZN':'NQ=F','PLTR':'NQ=F','QQQ':'NQ=F','SPY':'ES=F','USO':'CL=F'}
rows=[]
for sym,f in MAP.items():
    d=json.load(open(f'{S}/gt/{sym}.json')); tok=series([(b[0],b[4]) for b in d['ohlcv']])
    first=datetime.datetime.fromtimestamp(tok[0][0],ny).date()
    day=first
    while day<=datetime.date(2026,9,21):
        if day.weekday()==4:
            fri=datetime.datetime.combine(day,datetime.time(),ny); sun=fri+datetime.timedelta(days=2)
            T=lambda base,h,m=0: base.replace(hour=h,minute=m)
            tf,_=at(tok,T(fri,20)); tp,tpt=at(tok,T(sun,20)); t30,_=at(tok,T(sun,20,30)); t60,_=at(tok,T(sun,21))
            ff,fft=at(fut[f],T(fri,17)); fs,fst=at(fut[f],T(sun,20))
            # require futures Sunday bar actually from Sunday evening and token bars near the times
            if None not in (tf,tp,t30,t60,ff,fs) and fst>=T(sun,18).timestamp() and fft>=T(fri,16).timestamp() and tpt>=T(sun,19).timestamp():
                fut_move=fs/ff-1; dex_weekend=tp/tf-1
                rows.append(dict(sym=sym,fri=str(day),fut_move=fut_move,dex_weekend=dex_weekend,
                                 expected_jump=fut_move-dex_weekend,jump30=t30/tp-1,jump60=t60/tp-1))
        day+=datetime.timedelta(days=1)
pct=lambda x:f'{x*100:+.2f}%'
print(f'{len(rows)} token-weekends, {len(set(r["fri"] for r in rows))} weekends')
for r in sorted(rows,key=lambda r:(r['fri'],r['sym'])):
    print(f"{r['fri']} {r['sym']:5} futures Fri17->Sun20 {pct(r['fut_move'])}  DEX Fri20->Sun20 {pct(r['dex_weekend'])}  expected {pct(r['expected_jump'])}  actual jump 30m {pct(r['jump30'])} 60m {pct(r['jump60'])}")
x=[r['expected_jump'] for r in rows]; y=[r['jump60'] for r in rows]
if len(rows)>3:
    print('corr(expected, actual 60m jump) = %.2f'%st.correlation(x,y))
    b=st.linear_regression(x,y); print('slope %.2f intercept %s'%(b.slope,pct(b.intercept)))
    big=[r for r in rows if abs(r['expected_jump'])>=0.003]
    hit=sum((r['expected_jump']>0)==(r['jump60']>0) for r in big)
    print(f'|expected| >= 0.30%: n={len(big)} direction hit {hit}/{len(big)}; mean captured if traded in expected direction = {pct(st.mean([abs(r["jump60"]) if (r["expected_jump"]>0)==(r["jump60"]>0) else -abs(r["jump60"]) for r in big])) if big else "n/a"}')
    print('mean |actual 60m jump| all: %s'%pct(st.mean(abs(v) for v in y)))
