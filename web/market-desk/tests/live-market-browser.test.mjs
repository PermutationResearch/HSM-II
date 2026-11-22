// Perpetuals flow in the chat: trades with the buy/sell split, funding as a chart plus the cross-venue table, open
// interest facts, OKX liquidations and a held feed. The server is a fixture; client and registry are real.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const T=1794132000;
const trades=Array.from({length:15},(_,i)=>({time:T-i*10,side:i%3?'buy':'sell',price:75000+i,size:0.1,notional:7500+i/10}));
const events=[
  {type:'evidence',name:'get_trades',data:{kind:'perp_trades',venue:'hyperliquid',symbol:'BTC',source:'Hyperliquid public trades',observed_at:T,trades,buy_notional:75000,sell_notional:37500,vwap:75007,note:'Recent fills only.'}},
  {type:'evidence',name:'get_funding',data:{kind:'perp_funding',venue:'hyperliquid',symbol:'BTC',source:'Hyperliquid funding',observed_at:T,current:{time:T,rate:0.0000125},mean_annualized:0.1095,history:[0,1,2,3].map(i=>({time:T-(3-i)*3600,rate:0.0000125*(i+1)})),
    predicted:[{venue:'Binance',rate:0.0000542,interval_hours:8,annualized:0.059382},{venue:'Hyperliquid',rate:0.0000125,interval_hours:1,annualized:0.1095}],note:'Positive: longs pay shorts.'}},
  {type:'evidence',name:'get_open_interest',data:{kind:'perp_open_interest',venue:'hyperliquid',symbol:'BTC',observed_at:T,open_interest:42035.1,open_interest_usd:3189497488,mark_price:75877,oracle_price:75892,premium:-0.00017,funding:0.0000125,volume_24h_usd:495907073,note:'One side of all positions.'}},
  {type:'evidence',name:'get_liquidations',data:{kind:'liquidations',venue:'okx',underlying:'BTC-USDT',observed_at:T,window_start:T-3600,long_notional:313390.75,short_notional:3976,liquidations:[{time:T,instrument:'BTC-USDT-SWAP',position:'long',price:75844.7,size_base:1,notional:75844.7},{time:T-60,instrument:'BTC-USDT-SWAP',position:'short',price:76000,size_base:0.05,notional:3800}],note:'OKX only.'}},
  {type:'evidence',name:'watch_feed',data:{kind:'live_feed',venue:'hyperliquid',symbol:'BTC',channel:'trades',running:true,error:null,started_at:T-60,observed_at:T,messages:9,trades_seen:41,buy_notional:1000,sell_notional:3000,last_price:75873,recent:[{time:T,side:'buy',price:75873,size:0.01}],book:null,note:'Held by this workspace.'}},
  {type:'answer',text:'Funding is positive on both venues: 0.0000125 (get_funding: current.rate) an hour, 0.059382 (get_funding: predicted[0].annualized) a year on Binance, and -0.00002 (get_funding: history[0].rate) at the low.'},{type:'done'}];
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
    const page=await browser.newPage({viewport:{width,height:1600}});page.setDefaultTimeout(8000);await page.goto(`http://127.0.0.1:${server.address().port}/`);
    await page.getByLabel('Research question').fill('BTC perp flow');await page.getByRole('button',{name:'Send'}).click();
    await page.getByText(/Funding is positive on both venues/).waitFor();
    assert.match(await page.locator('.answer, .message, article').filter({hasText:'Funding is positive'}).last().innerText(),/0\.0013% an hour, 5\.9% a year on Binance, and -0\.002% at the low/,'hourly funding keeps two significant digits; negative rates format too');
    await page.evaluate(()=>document.querySelectorAll('details.work-row').forEach(d=>{d.open=true}));
    const tradesCard=page.locator('.card').filter({has:page.getByRole('heading',{name:/BTC trades$/})});
    assert.match(await tradesCard.locator('.flow-split').innerText(),/Buys \$75K[\s\S]*Sells \$37\.5K/);
    assert.equal(await tradesCard.locator('.flow-row:not(.flow-head)').count(),12,'twelve fills shown');
    assert.match(await tradesCard.innerText(),/3 more fills/);
    assert.equal(await tradesCard.locator('.flow-row.sell').count(),4,'sell rows are marked');
    const share=await tradesCard.locator('.flow-split-bar .buy').evaluate(e=>e.style.width);assert.equal(share,'66.7%');
    const funding=page.locator('.funding-card');
    // Funding opens as bars (owner, 2026-11-22): one bar per payment, annualized; Line stays one click away.
    assert.deepEqual([await funding.locator('rect.plot-bar').count(),await funding.locator('polyline.plot-line').count()],[4,0],'hourly funding drawn as one annualized bar per payment');
    await funding.getByRole('button',{name:'Line',exact:true}).click();
    assert.equal(await funding.locator('polyline.plot-line').count(),1,'and as one line when the reader picks Line');
    assert.match(await funding.innerText(),/Mean 10\.95% a year over 4 payments/);
    assert.match(await funding.locator('.flow-table.funding').innerText(),/Binance\s+0\.0054%\s+8 h\s+5\.94%/);
    const oi=page.locator('.card').filter({has:page.getByRole('heading',{name:/BTC open interest$/})});
    assert.match(await oi.locator('.book-top').innerText(),/42,035\.1 BTC · \$3\.19B at mark/);
    assert.match(await oi.innerText(),/Oracle\s+75,892/);
    const liq=page.locator('.card').filter({has:page.getByRole('heading',{name:/BTC-USDT liquidations$/})});
    assert.match(await liq.locator('.flow-split').innerText(),/Shorts squeezed \$4K[\s\S]*Longs liquidated \$313\.4K/);
    assert.match(await liq.locator('.flow-row:not(.flow-head)').first().innerText(),/Long\s+75,844\.7\s+\$75\.8K/);
    const feed=page.locator('.card').filter({has:page.getByRole('heading',{name:/BTC live trades$/})});
    assert.match(await feed.innerText(),/Running · started .* · 9 messages/);
    assert.match(await feed.locator('.book-top').innerText(),/Last 75,873 · 41 fills seen/);
    const overflow=await page.evaluate(()=>document.documentElement.scrollWidth-document.documentElement.clientWidth);
    assert.ok(overflow<=0,`no horizontal scroll at ${width}px (overflow ${overflow})`);
    if(width<500)assert.equal(await tradesCard.locator('.flow-row:not(.flow-head) span:nth-child(4)').first().isVisible(),false,'size column folds away on a phone');
    await page.close();
  }
  console.log('live-market browser: ok');
}finally{await browser?.close();server.close()}
