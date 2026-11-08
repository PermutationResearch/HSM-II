import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import { chromium, launchOptions } from './playwright-env.mjs';
const root=new URL('../',import.meta.url),now=Math.floor(Date.now()/1000),token=a=>'0x'+a.repeat(40),wallet=a=>'0x'+a.repeat(40);
const b0=Math.floor((now-900)/300)*300;
const win=(i,o,legs=2,wallets=1)=>({in_usd:i,out_usd:o,net_usd:i-o,legs,unpriced:0,wallets}),quiet=win(0,0,0,0);
const live=(m5,m15,prev,h1,over={})=>({m5,m15,prev_m15:prev,h1,largest_m15:null,series:Array.from({length:24},(_,k)=>({ts:now-now%300-(23-k)*300,in_usd:0,out_usd:0,net_usd:0,legs:0,unpriced:0})),...over});
const gmeSeries=live(quiet,quiet,quiet,quiet).series.map((b,k)=>k===23?{...b,in_usd:1000,out_usd:400,net_usd:600,legs:3}:b);
const stock=(symbol,t,buy,sell,over={})=>({token:token(t),symbol,buy_usd:buy,sell_usd:sell,net_usd:buy-sell,volume_usd:buy+sell,trades:4,buys:2,sells:2,unpriced:0,verified_trades:1,buyers:2,sellers:1,last_ts:now-60,last_observed_ts:now-60,share_pct:50,net_usd_1h:buy-sell,net_usd_prev_1h:0,volume_usd_1h:buy+sell,volume_usd_prev_1h:0,delta_net_1h:buy-sell,...over});
const stocks=[stock('GME','1',6000,5700,{live:live(win(100,300),win(1000,400,3,2),quiet,win(6000,5700,4,2),{series:gmeSeries,largest_m15:{usd:900,side:'buy',ts:now-120,tx:'0x'+'e'.repeat(64),verified:false}})}),stock('META','2',2000,10,{live:live(win(2000,0),win(2000,10),win(0,1000,1,1),win(2000,10))}),stock('NVDA','3',1200,1700,{unpriced:1,live:live(quiet,win(0,500,1,1),quiet,win(1200,1700))}),stock('IBM','4',0,0,{trades:0,unverified_legs:1,live:null,last_observed_ts:now-5000})];
const flow={schema:'stock-flow/v1',chain_id:4663,generated_at:now,
 window:{since:now-6*3600,window_seconds:6*3600,max_age_seconds:86400,bucket_seconds:300,from:b0,to:now-60,retained_fills:12,ingested_fills:12,collecting_since:now-1800},
 totals:{buy_usd:9200,sell_usd:7410,net_usd:1790,volume_usd:16610,trades:12,buys:6,sells:6,unpriced:1,verified_trades:12,unverified:{in_usd:2500,out_usd:900,in_legs:3,out_legs:2,unpriced:1,legs:5},buyers:5,sellers:3,stocks_traded:3,buy_share_pct:55.4,top3_share_pct:100,minted_usd:0,burned_usd:0,mints:0,burns:0},
 buckets:[{ts:b0,buy_usd:3000,sell_usd:5000,net_usd:-2000,trades:5,buys:2,sells:3,unpriced:0,unverified_legs:2,unverified_in_usd:1000,unverified_out_usd:900},{ts:b0+300,buy_usd:6200,sell_usd:2410,net_usd:3790,trades:7,buys:4,sells:3,unpriced:1,unverified_legs:3,unverified_in_usd:1500,unverified_out_usd:0}],
 live:{as_of:now,bucket_seconds:300,series_from:now-now%300-23*300,m5:quiet,m15:quiet,h1:quiet},stocks,most_bought:[stocks[0],stocks[1],stocks[2]],most_sold:[stocks[0],stocks[2],stocks[1]],net_delta:[stocks[1],stocks[2],stocks[0]],
 top_buyers:[{wallet:wallet('a'),buy_usd:5000,sell_usd:0,net_usd:5000,trades:3,buys:3,sells:0,unpriced:0,stocks:['GME','META'],last_ts:now-60}],
 top_sellers:[{wallet:wallet('b'),buy_usd:0,sell_usd:4000,net_usd:-4000,trades:2,buys:0,sells:2,unpriced:0,stocks:['GME'],last_ts:now-120}],
 top_observed_in:[{wallet:wallet('c'),in_usd:7000,out_usd:500,net_usd:6500,legs:9,verified_legs:0,unpriced:1,stocks:['GME','NVDA'],last_ts:now-30}],
 top_observed_out:[{wallet:wallet('d'),in_usd:0,out_usd:3000,net_usd:-3000,legs:4,verified_legs:2,unpriced:0,stocks:['META'],last_ts:now-45}],
 issuance:[],note:'Observed DEX swap legs; USD values are observed estimates, not verified spending.'};
const stockData={schema:'stocks/v1',chain_id:4663,generated_at:now,rows:[],coverage:{verified_contracts:0,observed_contracts:0},stock_buyers:{rows:[],coverage:{qualified_wallets:0}}};
 let requests=[],fail=false,provisionalOnly=false,legacy=false;
const b=await chromium.launch(launchOptions(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH ? {executablePath:process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH} : {}));
try{
 const p=await b.newPage({viewport:{width:1400,height:900}});const errors=[];p.on('pageerror',e=>errors.push(e.message));
 await p.route('**/*',async route=>{
  const url=new URL(route.request().url());if(url.host!=='stocks.test')return route.abort();
  if(url.pathname==='/api/stocks')return route.fulfill({json:stockData});
  if(url.pathname==='/api/stocks/tape')return route.fulfill({json:{schema:'stock-tape/v1',chain_id:4663,source:url.searchParams.get('source'),generated_at:now,stale:false,rows:[]}});
  if(url.pathname==='/api/stocks/pulse')return route.abort();
  if(url.pathname==='/api/stocks/flow'){requests.push(url.search);if(fail)return route.abort();const h=Number(url.searchParams.get('hours'))||24;const data=provisionalOnly?{...flow,totals:{...flow.totals,buy_usd:0,sell_usd:0,net_usd:0,volume_usd:0,trades:0,buys:0,sells:0,verified_trades:0},buckets:flow.buckets.map(b=>({...b,buy_usd:0,sell_usd:0,trades:0})),stocks:[stock('GME','1',0,0,{trades:0,unverified_legs:5,unverified_in_usd:2500,unverified_out_usd:900,last_observed_ts:now,live:live(win(2500,900,5,3),win(2500,900,5,3),quiet,win(2500,900,5,3))})],most_bought:[],most_sold:[],net_delta:[],top_buyers:[],top_sellers:[]}:flow;if(legacy){const {live:_,top_observed_in:_i,top_observed_out:_o,...old}=data;return route.fulfill({json:{...old,stocks:old.stocks.map(({live:__,...row})=>row)}});}return route.fulfill({json:{...data,window:{...data.window,since:now-h*3600,window_seconds:h*3600}}});}
  const path=url.pathname==='/stocks'?'stocks.html':url.pathname.slice(1);
  if(!['stocks.html','stocks.js','stock-tape.js','stock-pulse.js','stock-flow.js','stock-viz.mjs','stocks.css','win98.css','shell.js','position-sizing.mjs'].includes(path))return route.abort();
  return route.fulfill({body:await readFile(new URL(path,root)),contentType:path.endsWith('.js')||path.endsWith('.mjs')?'text/javascript':path.endsWith('.css')?'text/css':'text/html'});
 });
 await p.goto('http://stocks.test/stocks#screener');
 await p.waitForFunction(()=>document.querySelector('#stock-refresh')?.disabled===false);
 assert.equal(requests.length,0,'hidden money flow view does not fetch');
 await p.getByRole('tab',{name:'Money flow'}).click();
 await p.waitForFunction(()=>document.querySelectorAll('#stock-flow-tiles .pulse-tile').length===8);
 for(const id of ['stock-screener-view','stock-tape-view','stock-pulse-view'])assert.equal(await p.locator(`#${id}`).isHidden(),true,`${id} hidden while money flow shows`);
 assert.equal(requests[0],'?hours=6');
 const tiles=await p.locator('#stock-flow-tiles').innerText();
 assert.match(tiles,/Live stock flow · estimated in \/ out\s+\$11,700 \/ \$8,310/i,'live flow combines all observed legs');assert.match(tiles,/Verified net flow\s+\+\$1,790/i);assert.match(tiles,/Bought\s+\$9,200/i);assert.match(tiles,/Sold\s+\$7,410/i);assert.match(tiles,/55%/,'buy share of volume');assert.match(tiles,/none observed/,'issuance without mints says so');
 assert.match(await p.locator('#stock-flow-evidence').innerText(),/17 observed stock swap legs[\s\S]*12 fully verified/);
 assert.match(await p.locator('#flow-observed-legend').innerText(),/Observed in\s+\$11,700[\s\S]*Observed out\s+\$8,310/);
 assert.equal(await p.locator('#flow-observed-plot rect[fill="#2a78d6"]').count(),2,'short retained spans show separate five-minute live bars');
 assert.match(tiles,/Pending in \/ out legs\s+3 \/ 2[\s\S]*not counted in verified bought \/ sold/i,'pending legs are reported apart from bought and sold');
 assert.match(tiles,/verified swaps only/i);
 assert.equal(await p.locator('#stock-flow-tiles .pulse-hero .pulse-tile-value').evaluate(el=>el.className.includes('positive')),false,'observed volume is not presented as a positive verified net');
 // bought/sold columns: one hit target per interval; tooltip lists bought, sold, net
 await p.getByRole('button',{name:'1h',exact:true}).click();for(let i=0;i<50&&requests.at(-1)!=='?hours=1';i++)await p.waitForTimeout(20);
 await p.waitForFunction(()=>document.querySelector('#stock-flow-status')?.textContent.includes('window 1h')&&document.querySelectorAll('#flow-time-plot .pulse-hit').length<=13&&document.querySelectorAll('#flow-time-plot .pulse-hit').length>0);
 const column=p.locator('#flow-time-plot .pulse-hit[aria-label*="bought $6,200"]');assert.equal(await column.count(),1);
 await column.hover();await p.waitForFunction(()=>!document.querySelector('#stock-flow-tooltip').hidden);
 const tip=await p.locator('#stock-flow-tooltip').innerText();assert.match(tip,/\$6,200\s*bought/);assert.match(tip,/\$2,410\s*sold/);assert.match(tip,/\+\$3,790\s*net/);assert.match(tip,/1 unpriced/);
 assert.equal(await p.locator('#flow-time-plot rect[fill="#2a78d6"]').count(),2,'bought columns');assert.equal(await p.locator('#flow-time-plot rect[fill="#e34948"]').count(),2,'sold columns');
 assert.match(await p.locator('#flow-time-table').evaluate(el=>el.textContent),/\$3,000[\s\S]*\$5,000[\s\S]*−\$2,000/,'table view carries a signed net');
 // rankings and net delta
 assert.match(await p.locator('#flow-bought-plot').innerText(),/GME[\s\S]*\$6,000 · 4 legs[\s\S]*META[\s\S]*\$2,000 · 4 legs/,'observed inflow ranks stocks with leg counts');
 assert.match(await p.locator('#flow-sold-plot').innerText(),/GME[\s\S]*\$5,700[\s\S]*NVDA[\s\S]*\$1,700/);
 const net=await p.locator('#flow-net-plot').innerText();assert.match(net,/META[\s\S]*\+\$1,990/);assert.match(net,/NVDA[\s\S]*−\$500/);
 const metaBar=p.locator('#flow-net-plot rect[fill="#2a78d6"]'),nvdaBar=p.locator('#flow-net-plot rect[fill="#e34948"]');assert.equal(await metaBar.count(),2,'two net-buying bars');assert.equal(await nvdaBar.count(),1,'one net-selling bar');
 const center=await p.locator('#flow-net-plot svg').evaluate(el=>el.viewBox.baseVal.width/2);
 assert.ok(Number(await nvdaBar.first().getAttribute('x'))<center&&Number(await metaBar.first().getAttribute('x'))>=center,'selling extends left of the axis, buying right');
 // tables: per-stock flow with hour delta, wallet leaderboards with explorer links
 // live board: time-windowed net, pressure, sparkline, change vs prior 15m, largest print, sort and activity filter
 const boardSymbols=()=>p.locator('#flow-stocks-table tbody tr td:first-child').allInnerTexts();
 assert.match(await p.locator('#flow-stocks-table thead').innerText(),/Net 5m[\s\S]*Net 15m[\s\S]*Net 1h[\s\S]*Buy pressure 15m[\s\S]*Last 2h[\s\S]*Δ vs prior 15m[\s\S]*Largest 15m[\s\S]*Last leg[\s\S]*Verified net/);
 assert.equal(await p.locator('#flow-stocks figure, #flow-stocks').evaluate(el=>el.parentElement.firstElementChild===el),true,'the live board leads the flow charts');
 assert.deepEqual(await boardSymbols(),['META','GME','NVDA'],'default: |net 15m| descending, quiet stocks hidden');
 const gme=p.locator('#flow-stocks-table tbody tr',{hasText:'GME'}),meta=p.locator('#flow-stocks-table tbody tr',{hasText:'META'}),nvda=p.locator('#flow-stocks-table tbody tr',{hasText:'NVDA'});
 assert.match(await gme.innerText(),/−\$200\s+\+\$600\s+\+\$300\s+71% in[\s\S]*▲ \+\$600\s+3 · 2\s+\$900 in/,'GME row: windows, pressure, change, activity, largest print');
 assert.equal(await gme.locator('a[href="https://robinhoodchain.blockscout.com/tx/0x'+'e'.repeat(64)+'"]').count(),1,'largest print links to its transaction');
 assert.equal(await gme.locator('svg.flow-spark rect').count(),1,'sparkline draws only buckets with legs');
 assert.match(await meta.innerText(),/▲ \+\$2,990/,'change vs prior 15 minutes');
 assert.match(await nvda.locator('td').nth(1).innerText(),/^—$/,'a window without legs is a dash, not $0');
 assert.match(await gme.locator('td').last().innerText(),/\+\$300/,'verified net stays in its own column');
 assert.ok((await gme.locator('td').nth(2).evaluate(el=>getComputedStyle(el).backgroundColor)).startsWith('rgba(42, 120, 214'),'net-in cells are tinted blue');
 await p.locator('[data-board-sort="h1"]').click();assert.deepEqual(await boardSymbols(),['META','NVDA','GME'],'sort by |net 1h|');
 assert.equal(await p.locator('#flow-stocks-table th[aria-sort="descending"]').innerText(),'Net 1h');
 await p.locator('#flow-board-active').uncheck();assert.deepEqual(await boardSymbols(),['META','NVDA','GME','IBM'],'unfiltered board keeps quiet stocks last');
 assert.match(await p.locator('#flow-stocks-table tbody tr',{hasText:'IBM'}).innerText(),/IBM\s+—\s+—\s+—/);
 await p.locator('#flow-board-active').check();await p.locator('[data-board-sort="m15"]').click();
 assert.equal(await p.locator('#flow-stocks-table a[href="/verify/'+token('1')+'"]').count(),1,'stock links to its verification page');
 assert.match(await p.locator('#flow-buyers-table').innerText(),/Observed in[\s\S]*Estimated net[\s\S]*Verified[\s\S]*0xcccc…cccc\s+\$7,000\s+\+\$6,500\s+9 \(1 unpriced\)\s+None yet\s+GME, NVDA\s+\d+s ago/,'observed inflow ranks wallets with no verified legs');
 assert.match(await p.locator('#flow-sellers-table').innerText(),/0xdddd…dddd\s+\$3,000\s+−\$3,000\s+4\s+2 of 4\s+META/,'verified share of a wallet is shown');
 assert.equal(await p.locator('#flow-buyers-table a[href$="'+wallet('c')+'"]').getAttribute('rel'),'noopener noreferrer');
 assert.match(await p.locator('#stock-flow-note').innerText(),/not verified spending/);
 // charts render 1:1; failure keeps the frame; hash routing; mobile
 for(const id of ['flow-time-plot','flow-bought-plot','flow-net-plot']){const scale=await p.locator(`#${id} svg`).evaluate(el=>el.getBoundingClientRect().width/el.viewBox.baseVal.width);assert.ok(scale>0.98&&scale<1.02,`${id} renders 1:1, got ${scale.toFixed(3)}`);}
 fail=true;await p.locator('#stock-flow-refresh').click();await p.waitForFunction(()=>!document.querySelector('#stock-flow-message').hidden);
 assert.equal(await p.locator('#stock-flow-tiles .pulse-tile').count(),8,'failed refresh keeps the previous render');assert.match(await p.locator('#stock-flow-status').innerText(),/Delayed/);fail=false;
 assert.equal(await p.evaluate(()=>location.hash),'#flow');
 await p.goto('http://stocks.test/stocks');await p.waitForFunction(()=>document.querySelectorAll('#stock-flow-tiles .pulse-tile').length===8);
 assert.equal(await p.locator('#stock-flow-view').isVisible(),true,'money flow is the default view without a hash');
 assert.equal(await p.locator('#stock-screener-view').isHidden(),true,'screener waits behind its tab');
 provisionalOnly=true;await p.locator('#stock-flow-refresh').click();await p.waitForFunction(()=>document.querySelector('#stock-flow-evidence')?.textContent.includes('0 fully verified'));
 assert.match(await p.locator('#stock-flow-evidence').innerText(),/5 observed stock swap legs[\s\S]*0 fully verified/);
 assert.ok(await p.locator('#flow-observed-plot svg').count(),'observed activity remains charted with zero verified trades');
 assert.match(await p.locator('#flow-observed-stocks-plot').innerText(),/GME[\s\S]*\$3,400/,'observed leader shows where to inspect');
 assert.match(await p.locator('#flow-stocks-table').innerText(),/GME\s+\+\$1,600\s+\+\$1,600\s+\+\$1,600[\s\S]*None yet/,'live board leads with observed activity instead of zero verified totals');
 assert.equal(await p.locator('#flow-stocks-table tbody tr.flow-new',{hasText:'GME'}).count(),1,'a stock with a newer leg flashes');
 assert.equal(await p.locator('#flow-time-plot svg').count(),0,'verified chart stays empty with no verified trades');
 legacy=true;await p.locator('#stock-flow-refresh').click();await p.waitForFunction(()=>document.querySelector('#flow-stocks-table')?.textContent.includes('restart it'));
 assert.equal(await p.locator('#flow-stocks-table tbody tr').count(),1,'a server without live windows gets one explanatory row, not a false quiet board');
 assert.match(await p.locator('#flow-buyers-table').innerText(),/Bought[\s\S]*No verified buyers/,'a server without observed wallet rankings falls back to the verified tables');legacy=false;
 await p.setViewportSize({width:390,height:844});await p.waitForTimeout(250);
 assert.ok(await p.evaluate(()=>document.documentElement.scrollWidth<=window.innerWidth+1),'no horizontal page overflow on mobile');
 assert.deepEqual(errors,[]);
 console.log('stock money flow UI: hidden no-fetch, signed hero, bought/sold columns with tooltip and table, rankings, diverging net delta, per-stock and wallet tables, 1:1 render, failure hold, hash routing and mobile passed');
}finally{await b.close();}
