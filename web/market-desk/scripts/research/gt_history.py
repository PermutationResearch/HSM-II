import json,urllib.request,time,sys
S=sys.argv[1]
UA={'accept':'application/json','User-Agent':'curl/8.7.1'}
def get(url):
    for i in range(4):
        try: return json.load(urllib.request.urlopen(urllib.request.Request(url,headers=UA),timeout=30))
        except Exception as e:
            print('retry',e,flush=True); time.sleep(20)
    raise SystemExit('gave up '+url)
# find USDG pools for SPY and QQQ tokens
extra={}
for sym,tok in (('SPY','0x117cc2133c37b721f49de2a7a74833232b3b4c0c'),('QQQ','0xd5f3879160bc7c32ebb4dc785f8a4f505888de68')):
    d=get(f'https://api.geckoterminal.com/api/v2/networks/robinhood/tokens/{tok}/pools?page=1'); time.sleep(3)
    for p in d.get('data',[]):
        a=p['attributes']; rel=p['relationships']
        q=rel['quote_token']['data']['id'].split('_',1)[1].lower(); b=rel['base_token']['data']['id'].split('_',1)[1].lower()
        print(sym,a['address'][:16],a['name'],'reserve',a.get('reserve_in_usd'),'vol24',(a.get('volume_usd') or {}).get('h24'),flush=True)
        if '0x5fc5360d0400a0fd4f2af552add042d716f1d168' in (q,b) and sym not in extra: extra[sym]=(a['address'],tok)
pools={'NVDA':('0xd4eb21209c4d6093f80b5b84f5c45cc093ea14a3','0xd0601ce157db5bdc3162bbac2a2c8af5320d9eec'),
 'PLTR':('0x851680416a4f4e1c463d45171d61acddbc8554c0','0x894e1ec2d74ffe5aef8dc8a9e84686accb964f2a'),
 'META':('0x5875d407a42965b0e768c8925cea290e06fa50603ef34fc99eb92a1050e6ae36','0xc0d6457c16cc70d6790dd43521c899c87ce02f35'),
 'USO':('0x1f2ad5a274a776d8e1408292bde1d92d8fa7b6444acf14ad60b9c3e4e5b66420','0xa30fa36db767ad9ed3f7a60fc79526fb4d56d344'),
 'AMZN':('0x5619cb8420678b47997f20925eb01be8750c907d6226a0df5d7eafeff966346f','0x12f190a9f9d7d37a250758b26824b97ce941bf54')}
pools.update(extra)
for sym,(pool,tok) in pools.items():
    bars={}; before=None
    for page in range(12):
        url=f'https://api.geckoterminal.com/api/v2/networks/robinhood/pools/{pool}/ohlcv/minute?aggregate=15&limit=1000&currency=usd&token={tok}'+(f'&before_timestamp={before}' if before else '')
        L=get(url)['data']['attributes']['ohlcv_list']; time.sleep(3)
        if not L: break
        for r in L: bars[r[0]]=r
        nb=min(r[0] for r in L)
        if before and nb>=before: break
        before=nb
        if len(L)<1000: break
    json.dump(dict(symbol=sym,pool=pool,ohlcv=sorted(bars.values())),open(f'{S}/gt/{sym}.json','w'))
    import datetime; print(sym,len(bars),'bars from',datetime.datetime.utcfromtimestamp(min(bars)).date(),flush=True)
