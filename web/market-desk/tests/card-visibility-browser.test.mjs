// Cards stay readable (2026-11-09, live lending chat): a turn whose hidden internal reads pushed the work log past six
// rows folded every row, cards included, so the lending cards were invisible after the answer. Rows now count after
// merging and a row holding a card stays open. The same chat showed fully borrowed Morpho markets first with curve
// rates like 297995.80% and supply as "$27215.06M"; usable markets now lead, a curve rate reads as such, and sizes
// reach B. A funding chart showed a rate's change as "−80%"; a rate's change now reads in points.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const morpho={kind:'morpho_markets',source:'Morpho public API',chain:'ethereum',chain_id:1,note:'Variable Morpho rates before rewards.',more:0,markets:[
  {market_id:'0x'+'ab'.repeat(32),collateral:'PAXG',loan:'USDC',supply_usd:27215060000,utilization:1,borrow_apy:2979.958,supply_apy:2979.9,flags:['fully_borrowed'],rate_meaningful:false},
  {market_id:'0x'+'cd'.repeat(32),collateral:'cbBTC',loan:'USDC',supply_usd:342270000,utilization:.8903,borrow_apy:.0531,supply_apy:.047,flags:[],rate_meaningful:true}]};
const t0=Date.UTC(2026,10,8)/1000,history=Array.from({length:24},(_,i)=>({time:t0+i*3600,rate:(i<12?10.95:2.15)/100/8760}));
const funding={kind:'perp_funding',venue:'backpack',source:'Backpack funding rates',symbol:'BTC_USDC_PERP',interval_hours:1,history,current:history.at(-1),note:'Funding per interval.'};
const line=e=>JSON.stringify(e)+'\n';
const events=[
  {type:'tool_progress',id:'m',label:'Reading Morpho lending markets',status:'running',tool:'list_morpho_markets'},{type:'tool_progress',id:'m',label:'Reading Morpho lending markets',status:'completed'},
  {type:'evidence',name:'list_morpho_markets',data:morpho},
  ...Array.from({length:5},(_,i)=>[{type:'tool_progress',id:`z${i}`,label:'Reading part of an earlier result',status:'running',tool:'zoom_evidence'},{type:'tool_progress',id:`z${i}`,label:'Reading part of an earlier result',status:'completed'}]).flat(),
  {type:'tool_progress',id:'v',label:'Reading funding rates',status:'running',tool:'get_funding'},{type:'tool_progress',id:'v',label:'Reading funding rates',status:'completed'},
  {type:'evidence',name:'get_funding',data:funding},
  {type:'answer',text:'cbBTC/USDC is the usable market.'},{type:'done'}];
const server=createServer(async(req,res)=>{
  if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(chat)}
  if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
  if(req.url==='/mcp-app-host.js'){res.setHeader('content-type','text/javascript');return res.end('')}
  if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end('{"threads":[],"errors":[]}')}
  if(req.url==='/ask'){for await(const c of req);res.writeHead(200,{'content-type':'application/x-ndjson'});for(const e of events)res.write(line(e));return res.end()}
  res.writeHead(200,{'content-type':'text/html'});res.end(html);
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));let browser;
try{
  browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
  const page=await browser.newPage({viewport:{width:1000,height:1000},locale:'en-US'});page.setDefaultTimeout(6000);
  await page.goto(`http://127.0.0.1:${server.address().port}/`);await page.evaluate(()=>{document.documentElement.dataset.chartStyle='rich'});
  await page.getByLabel('Research question').fill('Compare USDC lending rates on Morpho');await page.getByLabel('Research question').press('Enter');
  await page.locator('#messages .answer').getByText('cbBTC/USDC is the usable market.').waitFor();await page.waitForFunction(()=>!document.querySelector('.research-active'));
  const card=page.locator('.card',{hasText:'Morpho lending'});
  assert.ok(await card.isVisible(),'the card is visible after the answer');
  assert.equal(await card.evaluate(c=>c.closest('details:not([open])')),null,'the card is not inside a collapsed work-log row');
  assert.ok(await page.locator('.research-composition,.visual-card').first().isVisible(),'the chart is visible too');
  assert.deepEqual(await card.locator('.morpho-pair').allInnerTexts(),['cbBTC/USDC','PAXG/USDC'],'usable markets lead');
  const paxg=card.locator('.morpho-market',{hasText:'PAXG/USDC'});
  assert.equal(await paxg.locator('strong').innerText(),'curve-set','a fully borrowed market shows no fake rate');
  assert.equal(await card.getByText(/297995/).count(),0,'the curve rate is not printed as a market rate');
  assert.match(await paxg.innerText(),/\$27\.22B/,'sizes reach B');
  // Funding opens as bars (2026-11-22); the latest-value headline with its change belongs to the line view.
  const fundingChart=page.locator('.catalog-visual').filter({hasText:/funding/i}).first();await fundingChart.getByRole('button',{name:'Line',exact:true}).click();
  const delta=fundingChart.locator('.chart-delta').first();await delta.waitFor();
  assert.equal(await delta.innerText(),'−8.8 pp','a rate changes in points, not a percent of a percent');
}finally{await browser?.close();server.close()}
