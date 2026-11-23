// trade.xyz and Metric cards (2026-11-09): the HIP-3 board with signed moves and the other builder dexes, the Metric
// pool board (no Chain column when it covers one chain), a Metric quote with facts and a closed depth fill per side,
// and a pool whose feed is down shown as not quotable. Payloads come from the real tools on fakes. Fixture server; real
// client.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';
import {hip3Tools} from '../research/hip3-markets.mjs';
import {metricTools} from '../research/metric-pools.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const ctx=(coin,mark,prev,oracle,funding,oiUsd,vol)=>({coin,mark,prev_day_price:prev,oracle,funding_hourly:funding,open_interest_usd:oiUsd,volume_24h_usd:vol,max_leverage:10});
const [board]=hip3Tools({contexts:async()=>[ctx('xyz:NVDA',180,185,179.8,0.00004,246e6,745e6),ctx('xyz:GOLD',4100,4000,4101,0.00001,90e6,120e6)],dexes:async()=>[{name:'xyz',full_name:'XYZ'},{name:'flx',full_name:'Felix Exchange'}]});
const pool=(pair,tvl,status='healthy')=>({chain_id:4663,chain:'Robinhood Chain',pair,pool:`0x${String(tvl).padStart(40,'0')}`,tvl_usd:tvl,volume_24h_usd:tvl*10,lp_apr_7d_pct:42.5,markout_apr_7d_5m_pct:-3.25,tier:'green',status,token0:{symbol:pair.split('/')[0],decimals:18,price_usd:2000},token1:{symbol:'USDG',decimals:6,price_usd:1}});
const QUOTE={bid:1990,ask:2000,asks:[{price:2000,base:1,quote:2000,impact_bps:0},{price:2010,base:2,quote:4010,impact_bps:50}],bids:[{price:1990,base:1,quote:1990,impact_bps:0},{price:1980,base:2,quote:3970,impact_bps:60}]};
const [pools,quote]=metricTools({pools:async()=>({pools:[pool('WETH/USDG',900000),pool('TSLA/USDG',50,'feed_down')],total:2,complete:true}),quote:async(c,p)=>p.endsWith('50')?{status:'feed_down',bid:null,ask:null,bids:[],asks:[],time:1}:{status:'healthy',...QUOTE,time:1}});
const events=[];
for(const [name,data] of [['builder_perp_markets',await board.handler({})],['metric_pools',await pools.handler({chain:'robinhood'})],['metric_quote',await quote.handler({pair:'WETH',size_usd:3005})],['metric_quote',await quote.handler({pair:'TSLA'})]])events.push({type:'evidence',name,data});
const server=createServer(async(req,res)=>{
  if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(chat)}
  if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
  if(req.url==='/mcp-app-host.js'){res.setHeader('content-type','text/javascript');return res.end('')}
  if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end('{"threads":[],"errors":[]}')}
  if(req.url==='/ask'){for await(const c of req);res.writeHead(200,{'content-type':'application/x-ndjson'});for(const e of [...events,{type:'answer',text:'Done.'},{type:'done'}])res.write(JSON.stringify(e)+'\n');return res.end()}
  res.writeHead(200,{'content-type':'text/html'});res.end(html);
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));let browser;
try{
  browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
  const page=await browser.newPage({viewport:{width:1000,height:1000},locale:'en-US'});page.setDefaultTimeout(6000);const errors=[];page.on('pageerror',e=>errors.push(e.message));
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  await page.getByLabel('Research question').fill('Show the trade.xyz board and quote WETH on Metric');await page.getByLabel('Research question').press('Enter');
  await page.locator('#messages .answer').getByText('Done.').waitFor();
  const cards=page.locator('.options-card');assert.equal(await cards.count(),4,'one card per call');
  const fact=async(card,label)=>(await card.locator('.swap-fact').filter({has:page.locator('span',{hasText:new RegExp(`^${label}$`)})}).locator('strong').innerText());

  const b=cards.nth(0);
  assert.equal(await b.locator('.market-kicker').innerText(),'HIP-3 MARKETS · TRADE.XYZ · HYPERLIQUID');
  assert.equal(await fact(b,'Markets'),'2');
  const rows=b.locator('.opt-row:not(.opt-head)');assert.equal(await rows.count(),2);
  assert.match(await rows.first().innerText(),/^NVDA\s+180\s+−2\.70%\s+\+0\.111%\s+\+35\.0%\s+\$246M\s+\$745M$/,'one market a row, by 24h volume');
  assert.equal(await rows.first().locator('.tone-down').innerText(),'−2.70%','a fall is marked down');
  assert.match(await b.innerText(),/Other HIP-3 dexes: Felix Exchange \(flx\)\./);

  const p=cards.nth(1);
  assert.deepEqual(await p.locator('.opt-head span').allInnerTexts(),['Pair','TVL','24h volume','LP APR 7d','Markout APR','Tier · feed'],'one chain: no Chain column');
  assert.match(await p.locator('.opt-row:not(.opt-head)').nth(1).innerText(),/TSLA\/USDG[\s\S]*green · feed down$/);
  assert.equal(await p.locator('.feed-off').count(),1,'only the pool whose feed is down is dimmed');

  const q=cards.nth(2);
  assert.equal(await fact(q,'Spread'),'50.1 bps');
  assert.equal(await fact(q,'Buy \\$3,005'),'16.7 bps past the ask');
  assert.equal(await fact(q,'Depth within 50 bps'),'$2K bid · $4K ask');
  const paths=await q.locator('path.depth-bid, path.depth-ask').evaluateAll(ps=>ps.map(x=>x.getAttribute('d')));
  assert.equal(paths.length,2,'one depth fill per side');
  assert.ok(paths.every(d=>/ Z$/.test(d)),'each fill closes back to the axis');

  const t=cards.nth(3);
  assert.match(await t.innerText(),/Not quotable now: the pool reports feed down\. Metric's reference price is 2,000 USDG\./);
  assert.equal(await t.locator('svg').count(),0,'no depth chart without a quote');
  assert.equal(await page.getByText(/^\s*[\[{]"/).count(),0,'no raw JSON');
  assert.deepEqual(errors,[]);
}finally{await browser?.close();server.close()}
