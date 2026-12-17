// Thalex option cards (2026-11-09, phase 1 of the thalextech.github.io visuals): payoff, chain with smile, skew, term
// structure, futures basis and funding carry, each drawn from the real tools on the fixture market. Fixture server;
// real client.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';
import {thalexTools} from '../research/thalex-options.mjs';
import {market,NOW,EXPIRY} from './thalex-fixture.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const tools=Object.fromEntries(thalexTools(market(),{now:()=>NOW}).map(t=>[t.name,t.handler]));
const events=[];
for(const [name,args] of [['options_payoff',{legs:[{type:'call',strike:100000,expiry:EXPIRY},{type:'put',strike:100000,expiry:EXPIRY}]}],['option_chain',{expiry:EXPIRY}],['vol_skew',{}],['vol_term_structure',{}],['futures_basis',{}],['thalex_funding',{days:2}]])events.push({type:'evidence',name,data:await tools[name](args)});
const payoff=events[0].data;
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
  await page.getByLabel('Research question').fill('Price a 100k BTC straddle and show me the vol surface');await page.getByLabel('Research question').press('Enter');
  await page.locator('#messages .answer').getByText('Done.').waitFor();
  const cards=page.locator('.options-card');assert.equal(await cards.count(),6,'one card per tool');
  const pay=cards.nth(0);
  assert.equal(await pay.locator('h3').innerText(),'Long 100,000 straddle · Jan 14','the position is named');
  const facts=Object.fromEntries((await pay.locator('.swap-fact').evaluateAll(fs=>fs.map(f=>[f.querySelector('span').textContent,f.querySelector('strong').textContent]))));
  assert.equal(facts['Net debit'],`$${Math.round(payoff.net_premium).toLocaleString('en-US')}`);
  assert.equal(facts['Max profit'],'Unbounded');
  assert.equal(facts['Break-even at expiry'],payoff.breakevens.map(b=>`${+(b/1e3).toFixed(1)}K`).join(' / '),'break-evens read in K');
  assert.equal(await pay.locator('.xy-line').count(),3,'expiry, halfway and now curves');
  assert.equal(await pay.locator('.xy-marker-label').filter({hasText:'BE'}).count(),2,'both break-evens marked');
  await pay.locator('.xy-svg').hover();assert.match(await pay.locator('.xy-readout').innerText(),/^BTC .+ · At expiry .+ · Halfway .+ · Now /,'the readout follows the pointer');
  const chain=cards.nth(1);
  assert.equal(await chain.locator('.chain-row.atm strong').innerText(),'100,000','the strike nearest the forward is highlighted');
  assert.equal(await chain.locator('.xy-dot').count(),9,'one smile point per strike');
  const skew=cards.nth(2);
  assert.equal(await skew.locator('.swap-fact strong').nth(1).innerText(),'puts dearer than calls');
  assert.match(await skew.locator('.opt-row:not(.opt-head)').nth(2).innerText(),/^30d\s/,'tenor rows in order');
  const term=cards.nth(3);assert.equal(await term.locator('.xy-dot').count(),2,'one ATM point per expiry');
  const basis=cards.nth(4);assert.equal(await basis.locator('.opt-row:not(.opt-head)').count(),2);assert.match(await basis.innerText(),/\+\$500/,'basis in dollars');
  assert.ok(await page.locator('.funding-card .research-composition').first().isVisible(),'funding draws the history chart');
  assert.match(await cards.nth(5).innerText(),/Long paid over 2 days\s+\+0\.072% of notional/,'carry reads as what a long paid');
  assert.equal(await page.getByText(/^\s*[\[{]"/).count(),0,'no raw JSON');
  assert.deepEqual(errors,[]);
}finally{await browser?.close();server.close()}
