import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import { chromium, launchOptions } from './playwright-env.mjs';
const root=new URL('../',import.meta.url),token='0x'+'1'.repeat(40),now=Math.floor(Date.now()/1000);
const quoteOnly={token,symbol:'AAPL',name:'Apple',identity_status:'verified',trade_price_usd:null,display_price_usd:220,display_price_kind:'oracle',display_price_at:now,oracle_usd:220,oracle_status:'available',oracle_stale:false,oracle_updated_at:now,observed_trades:0};
const stockData={schema:'stocks/v1',chain_id:4663,generated_at:now,rows:[quoteOnly],coverage:{verified_contracts:1,observed_contracts:0},stock_buyers:{rows:[],coverage:{qualified_wallets:0}}};
let requests=0,stockRequests=0,fail=false;
const b=await chromium.launch(launchOptions());
try{
 const p=await b.newPage({viewport:{width:1400,height:900}});const errors=[];p.on('pageerror',e=>errors.push(e.message));
 await p.route('**/*',async route=>{
  const url=new URL(route.request().url());if(url.host!=='stocks.test')return route.abort();
  if(url.pathname==='/api/stocks'){stockRequests++;return route.fulfill({json:stockData});}
  if(url.pathname==='/api/stocks/tape'){
   requests++;if(fail)return route.abort();
   const source=url.searchParams.get('source'),origin=source==='reference'?'rhtrenches-public':'live-rpc';
   return route.fulfill({json:{schema:'stock-tape/v1',chain_id:4663,source,generated_at:Math.floor(Date.now()/1000),stale:false,source_name:source==='reference'?'rhtrenches.com':'Local chain observations',note:'Source trades only',rows:[
    {id:'buy',token,symbol:'AAPL',name:'Apple',ts:now,side:'buy',activity:source==='reference'?'received':'buy',activity_label:source==='reference'?'Received':'Buy',activity_evidence:source==='reference'?'receipt-transfer':'verified-swap',activity_note:'Evidence checked',movement_amount:2,recipient_count:source==='reference'?208:null,value_basis:source==='reference'?'source_estimate':'observed_trade',reported_side:source==='reference'?'buy':null,price_usd:220,usd:440,amount:2,tx:'0x'+'a'.repeat(64),origin,canonicality:'unconfirmed'},
    ...(source==='reference'?[{id:'distribution',token,symbol:'AAPL',name:'Apple',ts:now-0.5,side:null,activity:'distributed',activity_label:'Distributed',activity_evidence:'receipt-distribution',activity_note:'PoolManager-funded fee payout',movement_amount:2,recipient_count:1,value_basis:'source_estimate',reported_side:'buy',price_usd:null,usd:null,amount:2,tx:'0x'+'c'.repeat(64),origin,canonicality:'external'}]:[]),
    ...(source==='reference'?[{id:'claim',token,symbol:'AAPL',name:'Apple',ts:now-0.75,side:null,activity:'claimed',activity_label:'Claimed',activity_evidence:'receipt-claim',activity_note:'Claim receipt checked',movement_amount:2,recipient_count:58,value_basis:'source_estimate',reported_side:'buy',price_usd:null,usd:null,amount:2,tx:'0x'+'d'.repeat(64),origin,canonicality:'external'}]:[]),
    ...(source==='reference'?[{id:'airdrop',token,symbol:'AAPL',name:'Apple',ts:now-0.9,side:null,activity:'airdrop',activity_label:'Airdrop',activity_evidence:'receipt-fanout',activity_note:'Fan-out receipt checked',movement_amount:2,recipient_count:208,value_basis:'source_estimate',reported_side:'buy',price_usd:null,usd:null,amount:2,tx:'0x'+'e'.repeat(64),origin,canonicality:'external'}]:[]),
    {id:'sell',token,symbol:'AAPL',name:'Apple',ts:now-1,side:'sell',activity:source==='reference'?'unknown':'sell',activity_label:source==='reference'?'Unverified':'Sell',activity_evidence:source==='reference'?'unavailable':'verified-swap',value_basis:source==='reference'?'source_estimate':'observed_trade',price_usd:null,usd:null,amount:1,tx:'0x'+'b'.repeat(64),origin,canonicality:'safe'}]}});
  }
  const path=url.pathname==='/stocks'?'stocks.html':url.pathname.slice(1);
  if(!['stocks.html','stocks.js','stock-tape.js','stocks.css','win98.css','shell.js','position-sizing.mjs'].includes(path))return route.abort();
  return route.fulfill({body:await readFile(new URL(path,root)),contentType:path.endsWith('.js')||path.endsWith('.mjs')?'text/javascript':path.endsWith('.css')?'text/css':'text/html'});
 });
 await p.goto('http://stocks.test/stocks');
 assert.deepEqual(await p.getByRole('tab').allInnerTexts(),['Money flow','Live dashboard','Live stock tape','Screener'],'tab order');
 await p.getByRole('tab',{name:'Screener',exact:true}).click();
 await p.locator('#stock-body .stock-main-price').waitFor();
 assert.match(await p.locator('#stock-body .stock-main-price').innerText(),/\$220\.00/,'stock quote visible with zero observed trades');
 assert.match(await p.locator('#stock-body .stock-main-price').innerText(),/Chainlink reference/);
 assert.equal(await p.locator('#stock-tape-view').isHidden(),true);
 await p.getByRole('tab',{name:'Live stock tape'}).click();
 await p.waitForFunction(()=>document.querySelectorAll('#stock-tape-body tr').length===5);
 // The status line is role=status: polling every 3 s must not rewrite identical text (screen readers re-announce every write).
 {const before=requests;await p.evaluate(()=>{window.__statusWrites=0;new MutationObserver(list=>{window.__statusWrites+=list.length;}).observe(document.getElementById('stock-tape-status'),{childList:true,characterData:true,subtree:true});});
  for(let i=0;i<60&&requests<before+2;i++)await p.waitForTimeout(200);
  assert.ok(requests>=before+2,'two more polls happened');
  assert.equal(await p.evaluate(()=>window.__statusWrites),0,'unchanged status text is not rewritten');}
 assert.equal(await p.locator('#stock-screener-view').isHidden(),true,'one focused view at a time');
 assert.match(await p.locator('#stock-tape-body').innerText(),/RECEIVED.*AAPL/s);
 assert.match(await p.locator('#stock-tape-body tr').nth(0).innerText(),/1 of 208 recipients/,'batch context is visible on the row without expanding details');
 assert.match(await p.locator('#stock-tape-body tr').nth(0).locator('details').evaluate(el=>el.textContent),/one of 208 distinct wallets that received AAPL in this transaction/,'collapsed details spell out the batch');
 assert.match(await p.locator('#stock-tape-body tr').nth(1).innerText(),/Only recipient in this transaction/,'a single-recipient receipt says so');
 assert.match(await p.locator('#stock-tape-body tr').nth(2).innerText(),/CLAIMED.*AAPL.*1 of 58 recipients/s,'claimed rows are labeled and carry batch context');
 assert.match(await p.locator('#stock-tape-body tr').nth(3).innerText(),/AIRDROP.*AAPL.*Fan-out receipt checked.*1 of 208 recipients/s,'airdrop rows are labeled and carry batch context');
 assert.doesNotMatch(await p.locator('#stock-tape-body tr').nth(4).innerText(),/recipient/,'unverified rows carry no batch claim');
 assert.equal(await p.locator('#stock-tape-body tr').nth(1).locator('td').nth(3).innerText(),'—','quote never substitutes for unpriced trade');
 await p.locator('#stock-tape-side').selectOption('buy');assert.match(await p.locator('#stock-tape-body').innerText(),/No retained stock activity/,'source BUY cannot enter verified buy filter');
 await p.locator('#stock-tape-side').selectOption('received');assert.equal(await p.locator('#stock-tape-body tr').count(),1);
 assert.match(await p.locator('#stock-tape-body').innerText(),/Estimated/,'delivery dollar value is labeled an estimate');
 await p.locator('#stock-tape-side').selectOption('airdrop');assert.equal(await p.locator('#stock-tape-body tr').count(),1,'airdrop has its own filter');
 await p.locator('#stock-tape-side').selectOption('claimed');assert.equal(await p.locator('#stock-tape-body tr').count(),1,'claimed has its own filter');assert.match(await p.locator('#stock-tape-body').innerText(),/CLAIMED.*AAPL/s);
 await p.locator('#stock-tape-side').selectOption('distributed');assert.equal(await p.locator('#stock-tape-body tr').count(),1);assert.match(await p.locator('#stock-tape-body').innerText(),/DISTRIBUTED.*AAPL/s);
 await p.locator('#stock-tape-side').selectOption('all');
 await p.locator('#stock-tape-side').selectOption('all');
 assert.equal(await p.getByLabel('Min size · USD', {exact:true}).count(),1,'tape exposes a USD size filter');
 const minSize=p.getByLabel('Min size · USD', {exact:true}),maxSize=p.getByLabel('Max size · USD', {exact:true});
 await maxSize.fill('440');
 assert.equal(await p.locator('#stock-tape-body tr').count(),1,'maximum includes its boundary and excludes unknown USD sizes');
 assert.match(await p.locator('#stock-tape-body').innerText(),/RECEIVED.*\$440\.00/s);
 await maxSize.fill('439');assert.match(await p.locator('#stock-tape-body').innerText(),/No retained stock activity/);
 await maxSize.fill('');await minSize.fill('440');
 assert.match(await p.locator('#stock-tape-body').innerText(),/RECEIVED.*\$440\.00/s,'minimum includes its boundary');
 await minSize.fill('441');assert.match(await p.locator('#stock-tape-body').innerText(),/No retained stock activity/);
 await maxSize.fill('100');assert.match(await p.locator('#stock-tape-size-error').innerText(),/Maximum.*minimum/);
 await maxSize.fill('');await minSize.fill('-1');assert.match(await p.locator('#stock-tape-size-error').innerText(),/non-negative/);
 await minSize.fill('0');await p.locator('#stock-tape-side').selectOption('unknown');
 assert.match(await p.locator('#stock-tape-body').innerText(),/No retained stock activity/,'size and side combine; unknown is not zero');
 await minSize.fill('');assert.match(await p.locator('#stock-tape-body').innerText(),/UNVERIFIED/,'clearing size restores unknown sizes');
 await p.locator('#stock-tape-side').selectOption('all');
 await p.locator('#stock-tape-search').fill('no match');assert.match(await p.locator('#stock-tape-body').innerText(),/No retained stock activity/);
 await p.locator('#stock-tape-search').fill('');
 await p.locator('#stock-tape-body details').first().evaluate(el=>{el.open=true;el.dataset.retained='yes';});
 await p.locator('#stock-tape-pause').click();const frozen=requests;await p.waitForTimeout(3200);assert.equal(requests,frozen,'pause stops automatic requests');
 assert.equal(await p.locator('#stock-tape-body details').first().getAttribute('data-retained'),'yes','unchanged refresh preserves rows instead of allocating a new table');
 assert.equal(await p.locator('#stock-tape-body details').first().evaluate(el=>el.open),true,'expanded evidence stays open during idle ticks');
 await p.locator('#stock-tape-source').selectOption('local');assert.doesNotMatch(await p.locator('#stock-tape-body').innerText(),/Source reported/,'changing source while paused cannot retain old source rows');
 await p.locator('#stock-tape-pause').click();await p.waitForFunction(()=>document.querySelectorAll('#stock-tape-body tr').length===2);
 assert.match(await p.locator('#stock-tape-status').innerText(),/Local chain/);assert.match(await p.locator('#stock-tape-body').innerText(),/Verified swap/);
 assert.doesNotMatch(await p.locator('#stock-tape-body').innerText(),/recipient/,'verified swaps carry no batch claim');
 await p.locator('#stock-tape-side').selectOption('buy');assert.match(await p.locator('#stock-tape-body').innerText(),/BUY.*AAPL/s);
 await p.locator('#stock-tape-side').selectOption('sell');assert.match(await p.locator('#stock-tape-body').innerText(),/SELL.*AAPL/s);
 await p.locator('#stock-tape-side').selectOption('all');
 fail=true;await p.waitForFunction(()=>document.querySelector('#stock-tape-status').textContent.includes('Source request failed'),null,{timeout:10000}).catch(async()=>{await p.waitForFunction(()=>document.querySelector('#stock-tape-status').textContent.includes('Failed to fetch'),null,{timeout:10000});});
 assert.equal(await p.locator('#stock-tape-body tr').count(),2,'failed refresh retains explicitly delayed rows');
 fail=false;
 await p.getByRole('tab',{name:'Screener',exact:true}).click();
 await p.waitForFunction(()=>document.querySelector('#stock-refresh')?.disabled===false);
 const screenerRequestsBeforeHandoff=stockRequests;
 await p.getByRole('link',{name:'View trades',exact:true}).click();
 await p.waitForFunction(()=>document.querySelector('#stock-tape-search').value.length>0);
 assert.equal(await p.locator('#stock-tape-search').inputValue(),token,'stock row opens its filtered tape');
 assert.equal(stockRequests,screenerRequestsBeforeHandoff,'opening tape does not fetch and rebuild the hidden stock screener');
 await p.setViewportSize({width:390,height:844});
 assert.equal(await p.locator('#stock-tape-view').isVisible(),true);assert.deepEqual(errors,[]);
 console.log('stock live UI: no-trade price, tabs, live source/side/search, pause, outage, filtered handoff and mobile passed');
}finally{await b.close();}
