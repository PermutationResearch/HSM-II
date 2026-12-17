// Deribit options cards (2026-11-09, what greeks.live shows): open interest by strike with max pain, open interest by
// expiry, block trades as rows of legs with large single trades, and the DVOL chart with IV rank. Each is drawn from
// the real tools on the fixture tape, and the kicker names the venue. Fixture server; real client.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';
import {thalexTools} from '../research/thalex-options.mjs';
import {market,NOW} from './thalex-fixture.mjs';
import {deribitMarket,EXPIRY_A,CODE_A} from './deribit-fixture.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const tools=Object.fromEntries(thalexTools(market(),{now:()=>NOW,deribit:deribitMarket()}).map(t=>[t.name,t.handler]));
const events=[];
for(const [name,args] of [['options_open_interest',{expiry:EXPIRY_A}],['options_open_interest',{}],['options_block_trades',{hours:24}],['dvol_history',{days:30}]])events.push({type:'evidence',name,data:await tools[name](args)});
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
  await page.getByLabel('Research question').fill('Where is BTC max pain, what blocks traded, and is vol cheap?');await page.getByLabel('Research question').press('Enter');
  await page.locator('#messages .answer').getByText('Done.').waitFor();
  const cards=page.locator('.options-card');assert.equal(await cards.count(),4,'one card per call: two open interest views, blocks, DVOL');
  const fact=async(card,label)=>(await card.locator('.swap-fact').filter({has:page.locator('span',{hasText:new RegExp(`^${label}$`)})}).locator('strong').innerText());

  const oi=cards.nth(0);
  assert.match(await oi.locator('.market-kicker').innerText(),/^OPEN INTEREST · DERIBIT · BTC$/,'the kicker names the venue');
  assert.equal(await fact(oi,'Max pain'),'$100,000');
  assert.equal(await fact(oi,'Put/call \\(OI\\)'),'0.85');
  assert.equal(await oi.locator('rect.oi-call').count(),5,'one call bar per strike');
  assert.equal(await oi.locator('rect.oi-put').count(),5,'one put bar per strike');
  const heights=await oi.locator('rect.oi-call').evaluateAll(r=>r.map(x=>+x.getAttribute('height')));
  assert.equal(heights.indexOf(Math.max(...heights)),3,'the tallest call bar is the 105k strike');
  assert.equal(await oi.locator('.xy-marker-label.pain').textContent(),'Max pain 100K','max pain is marked on the chart');

  const all=cards.nth(1);
  assert.match(await all.locator('h3').innerText(),/by expiry$/);
  assert.equal(await all.locator('.opt-row:not(.opt-head)').count(),2,'one row per expiry');
  assert.match(await all.locator('.opt-row:not(.opt-head)').first().innerText(),/^Jan 19\s+200\s+170\s+0\.85\s+\$37M\s+\$100,000$/);

  const blocks=cards.nth(2);
  assert.match(await blocks.locator('.market-kicker').innerText(),/^BLOCK TRADES · DERIBIT · BTC$/);
  assert.equal(await blocks.locator('.block-row').count(),1);
  assert.equal(await blocks.locator('.block-top strong').innerText(),'Put spread');
  assert.equal(await blocks.locator('.block-paid').innerText(),'taker paid $12,000','net premium signed from the taker');
  assert.deepEqual(await blocks.locator('.block-row .block-leg').allInnerTexts(),[`Buy 10 · ${CODE_A} 95,000 P · $2,000 · IV 51.0%`,`Sell 10 · ${CODE_A} 90,000 P · $800 · IV 58.0%`],'each leg on its own line');
  const big=events[2].data.large_trades[0];
  assert.deepEqual(await blocks.locator('.block-leg.large').allInnerTexts(),[`${new Date(big.time*1000).toISOString().slice(11,16)} UTC · Buy 5 · ${big.expiry_code} 100,000 C · $3,000 · IV 52.5% · $500K`],'one large single trade, on one line');

  const dvol=cards.nth(3);
  assert.equal(await fact(dvol,'IV rank'),'50%');
  assert.equal(await fact(dvol,'IV percentile'),'40%');
  assert.ok(await page.locator('.funding-card .research-composition').first().isVisible(),'DVOL draws its history chart');
  assert.equal(await page.getByText(/^\s*[\[{]"/).count(),0,'no raw JSON');
  assert.deepEqual(errors,[]);
}finally{await browser?.close();server.close()}
