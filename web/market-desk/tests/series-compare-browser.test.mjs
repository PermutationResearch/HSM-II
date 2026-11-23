// Series, comparisons and prediction scans in the chat: a series chart, the lending table with its best rows, basis
// and cost cards, the resolution calendar, candidate pairs, a liquidity walk, a calibration table, and the store's
// status, quality, export and job cards. The server is a fixture; client and registry are real.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const T=1794134000,D=86400,ev=(name,data)=>({type:'evidence',name,data});
const events=[
  ev('get_series',{kind:'price_series',series_id:'fx:ecb:USD/JPY:1d',series_kind:'fx',venue:'ecb',symbol:'USD/JPY',interval:'1d',source:'ECB reference rates',rows:[0,1,2,3].map(i=>({time:T-(3-i)*D,close:158+i/10})),summary:{first:{time:T-3*D,close:158},last:{time:T,close:158.3},change_pct:0.19,points:4},stored:null,note:'ECB fixings.'}),
  ev('compare_lending',{kind:'lending_compare',asset:'USDC',chains:['ethereum'],rows:[{protocol:'Aave v3',chain:'Ethereum',market:'AaveV3Ethereum',collateral:'any listed',supply_usd:2.8e9,supply_apy:0.0358,borrow_apy:0.0442,utilization:0.9,usable:true,flags:[]},{protocol:'Morpho',chain:'ethereum',market:'0x1',collateral:'WBTC',supply_usd:5e7,supply_apy:0.05,borrow_apy:0.03,utilization:0.9,usable:true,flags:[]},{protocol:'Morpho',chain:'ethereum',market:'0x2',collateral:'X',supply_usd:2e6,supply_apy:0.5,borrow_apy:0.6,utilization:1,usable:false,flags:['fully_borrowed']}],
    best_supply:{protocol:'Morpho',chain:'ethereum',collateral:'WBTC',supply_apy:0.05},cheapest_borrow:{protocol:'Morpho',chain:'ethereum',borrow_apy:0.03},errors:[{venue:'morpho base',error:'Morpho API returned HTTP 503'}],note:'Variable rates.'}),
  ev('basis_check',{kind:'basis_check',coin:'BTC',perp:{venue:'Hyperliquid',mark:75843,oracle:75866},spot:[{venue:'Coinbase',symbol:'BTC-USD',price:75752.77,basis_bps:11.91}],oracle_basis_bps:-3.03,funding_annualized:0.1095,errors:[{venue:'binance',error:'Binance refuses requests from this region (HTTP 451)'}],note:'Snapshots.'}),
  ev('true_cost',{kind:'true_cost',coin:'BTC',side:'long',notional_usd:50000,hold_hours:24,fees:{taker_fee_bps:4.5,usd:45},book:{entry_bps:0.07,exit_bps:0.07,usd:0.66},funding:{usd:14.06,basis:'mean of the last 168 hourly payments'},total_usd:59.72,total_bps:11.94,note:'Modeled.'}),
  ev('resolution_calendar',{kind:'resolution_calendar',hours:48,kalshi:{scanned:4210,markets:[{ticker:'KXA',title:'Godzilla Minus Zero Rotten Tomatoes score?',outcome:'Above 90',close_time:'2026-11-09T15:00:00Z',midpoint:0.11,volume_24h:69229}]},polymarket:null,errors:[{venue:'polymarket',error:'Polymarket Gamma returned HTTP 503'}],note:'Close times as stated.'}),
  ev('divergence_scan',{kind:'divergence_scan',scanned:{polymarket_events:25,kalshi_events:25},pairs:[{kalshi_title:'2028 Democratic presidential nominee',polymarket_title:'Democratic Presidential Nominee 2028',outcomes:[{kalshi_ticker:'KXN-GN',kalshi_outcome:'Gavin Newsom',kalshi_price:0.31,polymarket_price:0.29,gap_pp:2}]}],note:'Candidates only.'}),
  ev('liquidity_check',{kind:'liquidity_check',venue:'kalshi',market:'Fed hike 25bps',contracts:500,best_bid:0.76,best_ask:0.77,spread:0.01,midpoint:0.765,depth_1c:{bids:38599,asks:249794},buy_yes:{filled:500,unfilled:0,average_price:0.77,slippage_vs_mid:0.005,cost:385},sell_yes:{filled:300,unfilled:200,average_price:0.76,slippage_vs_mid:0.005,cost:228},note:'Displayed levels only.'}),
  ev('study_kalshi_calibration',{kind:'kalshi_calibration',series:'KXFEDDECISION',days_before:7,threshold:0.5,samples:10,brier:0.0455,base_rate_yes:0.2,thin:true,buckets:[{range:'0–20¢',markets:7,mean_price:0.0286,resolved_yes:0},{range:'20–40¢',markets:0},{range:'80–100¢',markets:1,mean_price:0.88,resolved_yes:1}],threshold_rule:{markets:3,resolved_yes:0.67,mean_price:0.7},note:'Not independent.'}),
  ev('series_status',{kind:'series_status',series:[{series_id:'crypto:coinbase:BTC-USD:1d',symbol:'BTC-USD',source:'coinbase',interval:'1d',rows:200,first_time:T-200*D,last_time:T}],jobs:[{id:'j1',label:'Backfill BTC (crypto, 1d, 200 days)',status:'done',started_at:T}]}),
  ev('quality_check',{kind:'quality_check',series_id:'equity:yahoo:AAPL:1d',stored:false,rows:250,first:T-365*D,last:T,verdict:'warnings',issues:[{type:'gaps',count:1,largest:[{from:T-30*D,to:T-22*D,missing_steps:7}]},{type:'outlier_moves',count:1,largest:[{time:T-10*D,move_pct:-12.5}]}],note:'Judged on its own step.'}),
  ev('export_data',{kind:'export',series_id:'crypto:coinbase:BTC-USD:1d',format:'csv',path:'/Users/me/.market-desk/exports/crypto_coinbase_BTC-USD_1d-2026-11-08.csv',rows:200,bytes:16921,sha256:'10b5'.padEnd(64,'0'),note:'Owner-only.'}),
  ev('backfill_series',{kind:'job',job:{id:'j2',label:'Backfill ETH (crypto, 1d, 365 days)',status:'queued',started_at:null},note:'Runs in the background.'}),
  {type:'answer',text:'Here is the comparison.'},{type:'done'}];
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
  for(const width of [1100,390]){
    const page=await browser.newPage({viewport:{width,height:2400}});page.setDefaultTimeout(8000);await page.goto(`http://127.0.0.1:${server.address().port}/`);
    await page.getByLabel('Research question').fill('Compare everything');await page.getByRole('button',{name:'Send'}).click();
    await page.getByText('Here is the comparison.').waitFor();
    await page.evaluate(()=>document.querySelectorAll('details.work-row').forEach(d=>{d.open=true}));
    const byTitle=t=>page.locator('.card').filter({has:page.getByRole('heading',{name:t})});
    assert.match(await page.locator('body').innerText(),/\+0\.19% from \d{4}-\d\d-\d\d to \d{4}-\d\d-\d\d · 4 points/,'series summary under the chart');
    const lending=byTitle('USDC lending · Aave and Morpho');
    assert.match(await lending.locator('.book-top').innerText(),/Best supply 5\.00% on Morpho ethereum \(WBTC collateral\) · Cheapest borrow 3\.00% on Morpho ethereum/);
    assert.equal(await lending.locator('.flow-row.muted').count(),1,'the fully borrowed market is dimmed');
    assert.match(await lending.innerText(),/morpho base: Morpho API returned HTTP 503/);
    assert.match(await byTitle('BTC perp vs spot').innerText(),/Coinbase BTC-USD\s+75,752\.77\s+\+11\.9 bp[\s\S]*binance: Binance refuses requests/);
    assert.match(await byTitle(/BTC long · \$50K for 24 h/).locator('.book-top').innerText(),/Modeled round trip \$59\.72 · 11\.9 bp of notional/);
    assert.match(await byTitle(/BTC long/).innerText(),/Funding paid\s+\$14\.06/);
    const cal=byTitle('Resolving within 2 days');
    assert.match(await cal.innerText(),/Godzilla Minus Zero Rotten Tomatoes score\? · Above 90[\s\S]*11¢/);
    assert.match(await cal.innerText(),/polymarket: Polymarket Gamma returned HTTP 503/);
    assert.match(await byTitle('Cross-venue candidates').innerText(),/none confirmed[\s\S]*2028 Democratic presidential nominee ↔ Democratic Presidential Nominee 2028[\s\S]*Gavin Newsom\s+31¢\s+29¢\s+\+2\.0 pp/);
    assert.match(await byTitle(/Kalshi · Fed hike 25bps/).innerText(),/Sell\s+300 \(200 unfilled\)\s+76¢/);
    const calib=byTitle('Kalshi KXFEDDECISION calibration');
    assert.equal(await calib.locator('.flow-row:not(.flow-head)').count(),2,'empty buckets are left out');
    assert.match(await calib.innerText(),/Brier 0\.0455 · 20\.00% resolved Yes · thin/);
    assert.match(await byTitle('Stored series').innerText(),/BTC-USD · coinbase · 1d\s+200[\s\S]*Backfill BTC \(crypto, 1d, 200 days\)\s+done/);
    const quality=byTitle(/Data quality/);
    assert.match(await quality.locator('.book-top').innerText(),/^Warnings · 250 rows/);
    assert.match(await quality.innerText(),/1 gap, largest 7 steps after[\s\S]*1 outlier move, largest -12\.5% on/);
    assert.match(await byTitle('Export written').innerText(),/200 rows · CSV[\s\S]*exports\/crypto_coinbase_BTC-USD_1d-2026-11-08\.csv/);
    assert.match(await byTitle('Backfill started').innerText(),/Backfill ETH \(crypto, 1d, 365 days\)\s+queued/);
    const overflow=await page.evaluate(()=>document.documentElement.scrollWidth-document.documentElement.clientWidth);
    assert.ok(overflow<=0,`no horizontal scroll at ${width}px (overflow ${overflow})`);
    await page.close();
  }
  console.log('series and compare browser: ok');
}finally{await browser?.close();server.close()}
