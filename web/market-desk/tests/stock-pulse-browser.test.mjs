import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import { chromium, launchOptions } from './playwright-env.mjs';
const root=new URL('../',import.meta.url),now=Math.floor(Date.now()/1000),token=a=>'0x'+a.repeat(40),tx=a=>'0x'+a.repeat(64);
const counts=o=>({claimed:0,airdrop:0,received:0,sent:0,distributed:0,swap:0,other:0,...o});
const bucket=(ts,c)=>({ts,counts:counts(c),usd:counts(Object.fromEntries(Object.entries(c).map(([k,v])=>[k,v*10]))),unpriced:0});
const b0=Math.floor((now-1500)/300)*300;
const pulse={schema:'stock-pulse/v1',chain_id:4663,generated_at:now,
 window:{from:b0,to:now-30,since:now-6*3600,bucket_seconds:300,window_seconds:6*3600,max_age_seconds:86400,max_rows:5000,retained_rows:9,ingested_rows:40,collecting_since:now-7200},
 totals:{events:9,counts:counts({claimed:5,airdrop:3,received:1}),usd:counts({claimed:50,airdrop:30,received:10}),usd_known:90,unpriced:0,wallets:7,batches:3,mechanisms:{claim:1,airdrop:1,distribution:0,swap:0,transfer:1,unverified:0}},
 activity:[bucket(b0,{claimed:2,airdrop:1}),bucket(b0+300,{claimed:3,airdrop:2,received:1})],
 stocks:[{token:token('1'),symbol:'MSFT',events:5,usd_estimate:50,unpriced:0,counts:counts({claimed:5}),wallets:5,last_ts:now-40},{token:token('2'),symbol:'MU',events:3,usd_estimate:30,unpriced:0,counts:counts({airdrop:3}),wallets:3,last_ts:now-60},{token:token('3'),symbol:'GME',events:1,usd_estimate:10,unpriced:0,counts:counts({received:1}),wallets:1,last_ts:now-90}],
 batches:[{tx:tx('a'),ts:now-40,mechanism:'claim',stocks:['MSFT'],rows:5,recipient_count:58,usd_estimate:50,unpriced:0},{tx:tx('b'),ts:now-60,mechanism:'airdrop',stocks:['MU'],rows:3,recipient_count:208,usd_estimate:30,unpriced:0},{tx:tx('c'),ts:now-90,mechanism:'transfer',stocks:['GME'],rows:1,recipient_count:1,usd_estimate:10,unpriced:0}],
 flows:[{mechanism:'claim',token:token('1'),symbol:'MSFT',events:5,wallets:5},{mechanism:'airdrop',token:token('2'),symbol:'MU',events:3,wallets:3},{mechanism:'transfer',token:token('3'),symbol:'GME',events:1,wallets:1}],
 quotes:{tracked:2,as_of:now-15,span_seconds:3600,ingested_points:8,gainers:[{token:token('1'),symbol:'MSFT',first_usd:490,last_usd:495,change_pct:1.02,from_ts:now-3600,as_of:now-15,points:4,series:[[now-3600,490],[now-2400,492],[now-1200,491],[now-15,495]]}],losers:[{token:token('2'),symbol:'MU',first_usd:950,last_usd:940,change_pct:-1.05,from_ts:now-3600,as_of:now-15,points:2,series:[[now-3600,950],[now-15,940]]}]},
 note:'Events are retained official-stock tape rows; USD values are estimates, never verified spending.'};
const stockData={schema:'stocks/v1',chain_id:4663,generated_at:now,rows:[],coverage:{verified_contracts:0,observed_contracts:0},stock_buyers:{rows:[],coverage:{qualified_wallets:0}}};
let pulseRequests=[],fail=false;
const b=await chromium.launch(launchOptions());
try{
 const p=await b.newPage({viewport:{width:1400,height:900}});const errors=[];p.on('pageerror',e=>errors.push(e.message));
 await p.route('**/*',async route=>{
  const url=new URL(route.request().url());if(url.host!=='stocks.test')return route.abort();
  if(url.pathname==='/api/stocks')return route.fulfill({json:stockData});
  if(url.pathname==='/api/stocks/tape')return route.fulfill({json:{schema:'stock-tape/v1',chain_id:4663,source:url.searchParams.get('source'),generated_at:now,stale:false,rows:[]}});
  if(url.pathname==='/api/stocks/pulse'){pulseRequests.push(url.search);if(fail)return route.abort();const h=Number(url.searchParams.get('hours'))||24;return route.fulfill({json:{...pulse,window:{...pulse.window,since:now-h*3600,window_seconds:h*3600}}});}
  const path=url.pathname==='/stocks'?'stocks.html':url.pathname.slice(1);
  if(!['stocks.html','stocks.js','stock-tape.js','stock-pulse.js','stocks.css','win98.css','shell.js','position-sizing.mjs'].includes(path))return route.abort();
  return route.fulfill({body:await readFile(new URL(path,root)),contentType:path.endsWith('.js')||path.endsWith('.mjs')?'text/javascript':path.endsWith('.css')?'text/css':'text/html'});
 });
 await p.goto('http://stocks.test/stocks');
 await p.waitForFunction(()=>document.querySelector('#stock-refresh')?.disabled===false);
 assert.equal(pulseRequests.length,0,'hidden dashboard does not fetch');
 await p.getByRole('tab',{name:'Live dashboard'}).click();
 await p.waitForFunction(()=>document.querySelectorAll('#stock-pulse-tiles .pulse-tile').length===6);
 assert.equal(await p.locator('#stock-screener-view').isHidden(),true);assert.equal(await p.locator('#stock-tape-view').isHidden(),true);
 assert.equal(pulseRequests[0],'?hours=6','default window is six hours');
 const tiles=await p.locator('#stock-pulse-tiles').innerText();
 assert.match(tiles,/Tape events retained\s+9/i);assert.match(tiles,/Claimed\s+5/i);assert.match(tiles,/Airdropped\s+3/i);assert.match(tiles,/\$90/);
 // stacked columns: legend lists only present series in fixed order, hit targets per interval, tooltip on hover and focus
 assert.deepEqual(await p.locator('#pulse-activity-legend li').allInnerTexts().then(a=>a.map(t=>t.split('\n')[0])),['Claimed','Airdrop','Received']);
 assert.ok(await p.locator('#pulse-activity-plot .pulse-hit').count()>=20,'a six-hour window draws one hit target per 15-minute interval');
 await p.getByRole('button',{name:'1h'}).click();
 await p.waitForFunction(()=>document.querySelectorAll('#pulse-activity-plot .pulse-hit').length<=13);
 for(let i=0;i<50&&pulseRequests.at(-1)!=='?hours=1';i++)await p.waitForTimeout(20);assert.equal(pulseRequests.at(-1),'?hours=1','window buttons refetch with their hours');
 const column=p.locator('#pulse-activity-plot .pulse-hit[aria-label*="6 events"]');assert.equal(await column.count(),1,'the fixture interval with six events has one hit target');
 await column.hover();await p.waitForFunction(()=>!document.querySelector('#stock-pulse-tooltip').hidden);
 const tip=await p.locator('#stock-pulse-tooltip').innerText();assert.match(tip,/3\s*Claimed/);assert.match(tip,/2\s*Airdrop/);assert.match(tip,/1\s*Received/);assert.match(tip,/\$30/,'tooltip carries the USD estimate');
 await p.mouse.move(5,5);await p.waitForFunction(()=>document.querySelector('#stock-pulse-tooltip').hidden);
 await column.focus();assert.equal(await p.locator('#stock-pulse-tooltip').isHidden(),false,'keyboard focus opens the tooltip');
 assert.match(await p.locator('#pulse-activity-table').evaluate(el=>el.textContent),/Claimed[\s\S]*Total[\s\S]*3/,'collapsed table view carries the numbers');
 assert.match(await p.locator('#pulse-flow-table').evaluate(el=>el.textContent),/Claim contracts\s*MSFT\s*5\s*5/,'flow table view lists mechanism, stock, events and wallets');
 // charts draw at one SVG unit per CSS pixel, so labels keep their type size whatever the panel width
 for(const id of ['pulse-activity-plot','pulse-stocks-plot','pulse-flow-plot']){const scale=await p.locator(`#${id} svg`).evaluate(el=>el.getBoundingClientRect().width/el.viewBox.baseVal.width);assert.ok(scale>0.98&&scale<1.02,`${id} renders 1:1, got ${scale.toFixed(3)}`);}
 const axisPx=await p.locator('#pulse-activity-plot .pulse-axis').first().evaluate(el=>parseFloat(getComputedStyle(el).fontSize));assert.ok(axisPx>=11,`axis type is at least 11px, got ${axisPx}`);
 // most active stocks: bars in rank order with direct value labels
 assert.match(await p.locator('#pulse-stocks-plot').innerText(),/MSFT[\s\S]*5 · \$50[\s\S]*MU[\s\S]*3 · \$30/);
 // flow ribbons: one per mechanism→stock, legend of mechanisms with counts
 assert.equal(await p.locator('#pulse-flow-plot .pulse-ribbon').count(),3);
 assert.match(await p.locator('#pulse-flow-legend').innerText(),/Claim contracts\s+5[\s\S]*Airdrop sprays\s+3/);
 await p.locator('#pulse-flow-plot .pulse-ribbon').first().dispatchEvent('mouseenter');assert.match(await p.locator('#stock-pulse-tooltip').innerText(),/5[\s\S]*Claim contracts → MSFT[\s\S]*5[\s\S]*wallets/,'ribbon tooltip: events lead, wallets follow');
 // quotes and batches
 const quotes=await p.locator('#pulse-quotes-table').innerText();assert.match(quotes,/MSFT[\s\S]*\+1\.02%/);assert.match(quotes,/MU[\s\S]*-1\.05%/);
 assert.equal(await p.locator('#pulse-quotes-table polyline').count(),2,'sparklines per mover');
 const batches=await p.locator('#pulse-batches-table').innerText();assert.match(batches,/Claim contracts\s+MSFT\s+5\s+58/);assert.match(batches,/Airdrop sprays\s+MU\s+3\s+208/);
 // window filter refetches with the chosen hours; refresh keeps the frame on failure
 await p.getByRole('button',{name:'24h'}).click();await p.waitForFunction(()=>document.querySelector('.pulse-range [data-hours="24"]').getAttribute('aria-pressed')==='true');
 for(let i=0;i<50&&pulseRequests.at(-1)!=='?hours=24';i++)await p.waitForTimeout(20);assert.equal(pulseRequests.at(-1),'?hours=24');
 fail=true;await p.locator('#stock-pulse-refresh').click();await p.waitForFunction(()=>!document.querySelector('#stock-pulse-message').hidden);
 assert.equal(await p.locator('#stock-pulse-tiles .pulse-tile').count(),6,'failed refresh keeps the previous render');assert.match(await p.locator('#stock-pulse-status').innerText(),/Delayed/);
 fail=false;
 // hash routing and mobile: no horizontal overflow
 assert.equal(await p.evaluate(()=>location.hash),'#pulse','tab clicks push a hash so the view survives reload');
 await p.goto('http://stocks.test/stocks');await p.waitForFunction(()=>document.querySelector('#stock-flow-view')&&!document.querySelector('#stock-flow-view').hidden);
 assert.equal(await p.locator('#stock-pulse-view').isHidden(),true,'money flow is the default view without a hash, not the dashboard');
 await p.goto('http://stocks.test/stocks#pulse');await p.waitForFunction(()=>document.querySelectorAll('#stock-pulse-tiles .pulse-tile').length===6);
 assert.equal(await p.locator('#stock-pulse-view').isVisible(),true,'#pulse opens the dashboard directly');
 await p.setViewportSize({width:390,height:844});await p.waitForTimeout(200);
 assert.ok(await p.evaluate(()=>document.documentElement.scrollWidth<=window.innerWidth+1),'no horizontal page overflow on mobile');
 assert.deepEqual(errors,[]);
 console.log('stock pulse UI: hidden no-fetch, tiles, stacked columns with legend/tooltip/table, ranked bars, flow ribbons, quote movers, batches, window filter, failure hold, hash routing and mobile passed');
}finally{await b.close();}
