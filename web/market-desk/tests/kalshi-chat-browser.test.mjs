// Kalshi results in the chat: markets as a priced list, a book as the shared ladder, and a Polymarket–Kalshi pair with
// its gap, both daily prices on one chart and both rules. The server is a fixture; client and registry are real.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const rule='If the Federal Reserve does a Hike of 25bps on December 09, 2026, then the market resolves to Yes.';
// A strike ladder: twelve "$X or above" strikes listed out of order, crossing 50 cents between $73,500 and $74,000.
const ladder=Array.from({length:12},(_,i)=>({ticker:`KXBTCD-L${i}`,outcome:`$${(71000+i*500).toLocaleString('en-US')} or above`,midpoint:+(0.97-i*0.085).toFixed(3),yes_bid:+(0.96-i*0.085).toFixed(3),yes_ask:+(0.98-i*0.085).toFixed(3),volume_24h:i===6?4400:120,rules:'Resolves on the CF Benchmarks BRTI.'})).reverse();
const events=[
  {type:'evidence',name:'search_kalshi',data:{kind:'kalshi',source:'Kalshi public market data',query:'btc price',observed_at:1794124800,series:[],note:'Indicative prices.',events:[{event_ticker:'KXBTCD-26NOV0817',title:'BTC price on Nov 8, 2026 at 5pm EST?',sub_title:'',markets:ladder}]}},
  {type:'evidence',name:'top_prediction_markets',data:{kind:'prediction_top',note:'Each list ranks within its own venue.',polymarket:{venue:'polymarket',unit:'USD traded in 24 h',events:[{rank:1,title:'LoL: Invictus Gaming vs Gen.G',volume_24h:17770089,lead:{question:'Gen.G wins?',outcome:'Yes',price:.725}}]},kalshi:{venue:'kalshi',unit:'contracts traded in 24 h',age_seconds:600,scanned_markets:187897,events:[{rank:1,title:'College Football National Championship Winner',volume_24h:3552850,lead:{ticker:'X',outcome:'Wake Forest',last_price:.02}}]}}},
  {type:'evidence',name:'search_kalshi',data:{kind:'kalshi',source:'Kalshi public market data',query:'fed decision',observed_at:1794124800,series:[{ticker:'KXFEDDECISION',title:'Fed meeting',category:'Economics'}],note:'Indicative prices.',
    events:[{event_ticker:'KXFEDDECISION-26DEC',title:'Fed decision in Dec 2026?',sub_title:'On Dec 9, 2026',markets:[{ticker:'KXFEDDECISION-26DEC-H25',outcome:'Hike 25bps',yes_bid:.76,yes_ask:.77,midpoint:.765,volume_24h:25337,rules:rule},{ticker:'KXFEDDECISION-26DEC-H0',outcome:'Fed maintains rate',yes_bid:.22,yes_ask:.23,midpoint:.225,volume_24h:9100,rules:'Hold.'}]}]}},
  {type:'evidence',name:'get_kalshi_book',data:{kind:'kalshi_book',ticker:'KXFEDDECISION-26DEC-H25',title:'Will the Fed hike by 25bps?',outcome:'Hike 25bps',bids:[{price:.76,size:38599},{price:.75,size:100}],asks:[{price:.77,size:249868},{price:.78,size:500}],best_bid:.76,best_ask:.77,spread:.01,note:'Yes asks are derived from resting No bids.'}},
  {type:'evidence',name:'compare_prediction_venues',data:{kind:'venue_pair',source:'Polymarket CLOB and Kalshi public data',gap_pp:.5,note:'An explicit pair.',
    venues:[{venue:'Polymarket',market:'Will the Fed increase rates by 25 bps?',outcome:'Yes',bid:.75,ask:.77,midpoint:.76,spread:.02,rules:'Upper bound rises 25 bps.'},{venue:'Kalshi',market:'Will the Fed hike by 25bps?',outcome:'Hike 25bps',bid:.76,ask:.77,midpoint:.765,spread:.01,rules:rule}],
    history:[{at:1793941200,label:'2026-11-05',polymarket:.655,kalshi:.65},{at:1794027600,label:'2026-11-06',polymarket:.765,kalshi:.77},{at:1794114000,label:'2026-11-07',polymarket:.765,kalshi:.77}]}},
  {type:'evidence',name:'list_morpho_markets',data:{kind:'morpho_markets',source:'Morpho public API',chain:'robinhood',chain_id:4663,note:'Variable Morpho rates before rewards.',more:0,markets:[{market_id:'0x'+'ab'.repeat(32),collateral:'NVDA',loan:'USDG',supply_usd:730303,utilization:.86,borrow_apy:.2476,supply_apy:.209,flags:[],rate_meaningful:true},{market_id:'0x'+'cd'.repeat(32),collateral:'ORBIT',loan:'SPCX',supply_usd:12808,utilization:1,borrow_apy:2979.9,supply_apy:2979,flags:['fully_borrowed'],rate_meaningful:false}]}},
  {type:'answer',text:'Both venues price a 25 bp hike near 76¢.'},{type:'done'}];
const server=createServer(async(req,res)=>{
  if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(chat)}
  if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
  if(req.url==='/mcp-app-host.js'){res.setHeader('content-type','text/javascript');return res.end('')}
  if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end('{"threads":[],"errors":[]}')}
  if(req.url==='/ask'){for await(const _ of req){}res.writeHead(200,{'content-type':'application/x-ndjson'});return res.end(events.map(e=>JSON.stringify(e)).join('\n')+'\n')}
  res.writeHead(200,{'content-type':'text/html'});res.end(html);
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));let browser;
try{
  browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
  const page=await browser.newPage({viewport:{width:1100,height:1400}});page.setDefaultTimeout(8000);await page.goto(`http://127.0.0.1:${server.address().port}/`);
  // The empty state types itself out like a terminal line, with the full sentence for screen readers from the start.
  if(await page.getByRole('button',{name:'Show sidebar'}).isVisible())await page.getByRole('button',{name:'Show sidebar'}).click();
  await page.locator('#new-chat').click();
  assert.equal(await page.locator('#welcome .sr-only').textContent(),'Start a conversation to explore a market or strategy.');
  await page.waitForFunction(()=>document.querySelector('#welcome .terminal-typed')?.textContent==='Start a conversation to explore a market or strategy.');
  assert.equal(await page.locator('#welcome .terminal-cursor').count(),1);
  await page.getByLabel('Research question').fill('Fed hike odds on Kalshi and Polymarket');await page.getByRole('button',{name:'Send'}).click();
  await page.getByText('Both venues price a 25 bp hike near 76¢.').waitFor();
  await page.evaluate(()=>document.querySelectorAll('details.work-row').forEach(d=>{d.open=true}));
  const markets=page.locator('.card').filter({has:page.getByRole('heading',{name:'Kalshi markets'})}).filter({hasText:'Fed decision in Dec 2026'});
  assert.match(await markets.innerText(),/Fed decision in Dec 2026\? · On Dec 9, 2026/);
  assert.match(await markets.locator('.kalshi-market').first().innerText(),/Hike 25bps\s+76\.5¢\s+76¢ \/ 77¢\s+25\.3K 24 h/,'outcome, midpoint, bid/ask and volume on one row');
  const book=page.locator('.card').filter({has:page.getByRole('heading',{name:/^Kalshi · Will the Fed hike/})});
  assert.match(await book.locator('.book-top').innerText(),/Best bid 76¢ · Best ask 77¢ · Spread 1¢/);
  assert.equal(await book.locator('.depth-row.bid').count(),2,'bids on the shared ladder');assert.equal(await book.locator('.depth-row.ask').count(),2,'asks on the shared ladder');
  const pair=page.locator('.card').filter({has:page.getByRole('heading',{name:'Polymarket vs Kalshi'})});
  assert.equal(await pair.locator('.venue-gap').innerText(),'Kalshi 76.5¢ · Polymarket 76¢ · gap +0.5 pp');
  assert.match(await pair.innerText(),/Polymarket\s+Yes · 75¢ \/ 77¢ · spread 2¢/);
  assert.equal(await pair.locator('polyline.plot-line').count(),2,'both venues share one chart');
  await pair.getByText('Both rules').click();
  assert.match(await pair.innerText(),/Kalshi: Will the Fed hike by 25bps\? — If the Federal Reserve does a Hike/);
  assert.match(await pair.innerText(),/Polymarket: Will the Fed increase rates by 25 bps\? — Upper bound rises 25 bps\./);
  const ladderRows=page.locator('.strike-ladder .strike-row:not(.strike-head)');
  assert.equal(await ladderRows.count(),9,'a window of nine strikes');
  const strikes=(await ladderRows.locator('.strike-label').allTextContents()).map(t=>Number(t.replace(/[^0-9]/g,'')));
  assert.deepEqual(strikes,[...strikes].sort((a,b)=>a-b),'strikes in ascending order');
  assert.equal(await page.locator('.strike-row.centre .strike-label').innerText(),'$74,000 or above','the row nearest 50 cents is the centre');
  assert.match(await page.locator('.strike-centre').innerText(),/crosses 50¢ near \$74,000/);
  assert.match(await page.locator('.strike-ladder').innerText(),/3 more strikes outside this window/);
  const top=page.locator('.card').filter({has:page.getByRole('heading',{name:'Most traded prediction markets'})});
  assert.match(await top.innerText(),/Displayed contract is selected by trading volume, not necessarily the event favorite/);
  assert.equal(await top.locator('.top-market').first().getAttribute('title'),'Most-traded contract: Gen.G wins?');
  assert.match(await top.innerText(),/Polymarket\s+USD traded in 24 h[\s\S]*1\s+LoL: Invictus Gaming vs Gen\.G\s+Yes 72\.5¢\s+\$17\.77M/);
  assert.match(await top.innerText(),/Kalshi\s+contracts traded in 24 h · ranked from 187\.9K open markets, 10 min old[\s\S]*College Football National Championship Winner\s+Wake Forest 2¢\s+3\.55M/);
  const lending=page.locator('.card').filter({has:page.getByRole('heading',{name:'Morpho lending · Robinhood Chain'})});
  assert.match(await lending.locator('.morpho-market:not(.morpho-head)').first().innerText(),/NVDA\/USDG\s+\$730\.3K\s+24\.76%\s+86\.00%/);
  assert.equal(await lending.locator('.morpho-market.curve-rate').count(),1,'a fully borrowed market is set apart');
  assert.match(await lending.locator('.morpho-market.curve-rate').innerText(),/fully borrowed/);
  console.log('kalshi chat: markets, book and venue pair render');
}finally{await browser?.close();await new Promise(r=>server.close(r))}
