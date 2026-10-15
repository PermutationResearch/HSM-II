import json,glob,datetime,statistics as st,sys
from zoneinfo import ZoneInfo
S=sys.argv[1]; ny=ZoneInfo('America/New_York')
def at(bars,dt):  # close of last bar starting before dt (bars are 15m, keyed by start ts)
    t=dt.timestamp(); c=[b for b in bars if b[0]+900<=t]
    return c[-1][4] if c else None
def win(bars,a,b): return [x for x in bars if a.timestamp()<=x[0]<b.timestamp()]
D=lambda s,h,m=0: datetime.datetime.fromisoformat(s).replace(hour=h,minute=m,tzinfo=ny)
rows=[]
for f in sorted(glob.glob(f'{S}/gt/*.json')):
    d=json.load(open(f)); bars=sorted(d['ohlcv']); sym=d['symbol']
    span=(datetime.datetime.fromtimestamp(bars[0][0],ny),datetime.datetime.fromtimestamp(bars[-1][0],ny))
    for fri,sun,mon in [('2026-09-11','2026-09-13','2026-09-14'),('2026-09-18','2026-09-20','2026-09-21')]:
        f16=at(bars,D(fri,16)); f20=at(bars,D(fri,20)); s20=at(bars,D(sun,20)); s2030=at(bars,D(sun,20,30)); s21=at(bars,D(sun,21)); m930=at(bars,D(mon,9,30)); m10=at(bars,D(mon,10))
        if None in (f20,s20,s2030,m10) or bars[0][0]>D(fri,19).timestamp(): continue
        wk=win(bars,D(fri,20),D(sun,20)); wd=win(bars,D(mon,10),D(mon,16))
        wvol=sum(x[5] for x in wk); wdvol=sum(x[5] for x in wd)
        rng=lambda bs: st.median([(x[2]-x[3])/x[4]*100 for x in bs]) if bs else None
        pct=lambda a,b: (a/b-1)*100
        rows.append(dict(sym=sym,wkd=fri,drift=pct(s20,f20),jump=pct(s2030,s20),total=pct(m10,f20),
          jump_to_mon930=pct(m930,s20),wk_hi=pct(max(x[2] for x in wk),f20),wk_lo=pct(min(x[3] for x in wk),f20),
          wk_vol=wvol,wk_hours=len(wk)/4,wkday_vol_6h=wdvol,wk_rng=rng(wk),wd_rng=rng(wd),
          absorbed=None if abs(pct(m10,f20))<0.15 else pct(s20,f20)/pct(m10,f20)))
print(f"{'sym':6}{'weekend':12}{'drift%':>8}{'jump%':>8}{'fri20->mon10%':>15}{'share_priced_by_sun20':>23}{'wk_vol$':>10}{'mon10-16_vol$':>15}{'rng15m wk/wd %':>18}")
for r in rows:
    ab='n/a (<0.15% move)' if r['absorbed'] is None else f"{r['absorbed']*100:.0f}%"
    print(f"{r['sym']:6}{r['wkd']:12}{r['drift']:8.2f}{r['jump']:8.2f}{r['total']:15.2f}{ab:>23}{r['wk_vol']:10.0f}{r['wkday_vol_6h']:15.0f}{r['wk_rng']:9.3f}/{r['wd_rng']:.3f}")
json.dump(rows,open(f'{S}/weekend_rows.json','w'))
