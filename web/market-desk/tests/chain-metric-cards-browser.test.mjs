// Bitcoin chain metric cards (2026-11-09): search lists Alpha Lab names marked available or with the reason they are
// not, and the coverage line; a metric draws a titled chart whose change reads in absolute terms for a ratio (a
// z-score showed "+11%" and its low "-84%"). Fixture server; real client; payloads from the real search.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';
import {searchChainMetrics} from '../research/bitcoin-chain-metrics.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const search=searchChainMetrics({query:'exchange balance sopr',limit:6});
const day=i=>new Date(Date.UTC(2026,9,1+i)).toISOString().slice(0,10),rows=Array.from({length:30},(_,i)=>({date:day(i),value:i<15?1.2:1.1}));
const metric={kind:'onchain_metric',source:'Bitview (Bitcoin Research Kit)',id:'mvrv_z',label:'MVRV Z-Score',unit:'z',how:'(market cap - realized cap) / standard deviation of market cap',parts:['market_cap','realized_cap'],rows,latest:1.1,latest_date:day(29),period_high:1.2,period_high_date:day(0),period_low:1.1,period_low_date:day(15),note:'Rebuilt from Bitview.'};
const server=createServer(async(req,res)=>{
  if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(chat)}
  if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
  if(req.url==='/mcp-app-host.js'){res.setHeader('content-type','text/javascript');return res.end('')}
  if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end('{"threads":[],"errors":[]}')}
  if(req.url==='/ask'){for await(const c of req);res.writeHead(200,{'content-type':'application/x-ndjson'});for(const e of [{type:'evidence',name:'search_bitcoin_chain_metrics',data:search},{type:'evidence',name:'bitcoin_chain_metric',data:metric},{type:'answer',text:'Done.'},{type:'done'}])res.write(JSON.stringify(e)+'\n');return res.end()}
  res.writeHead(200,{'content-type':'text/html'});res.end(html);
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));let browser;
try{
  browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
  const page=await browser.newPage({viewport:{width:1000,height:1000},locale:'en-US'});page.setDefaultTimeout(6000);
  await page.goto(`http://127.0.0.1:${server.address().port}/`);await page.evaluate(()=>{document.documentElement.dataset.chartStyle='rich'});
  await page.getByLabel('Research question').fill('Which on-chain metrics do we have, and show MVRV Z');await page.getByLabel('Research question').press('Enter');
  await page.locator('#messages .answer').getByText('Done.').waitFor();
  const card=page.locator('.card',{hasText:'Bitcoin chain metrics'});
  assert.match(await card.locator('.research-caption').first().innerText(),/^355 of 500 Alpha Lab on-chain metrics can be rebuilt from Bitview/);
  const ex=card.locator('.chain-metric',{hasText:'Exchange Balance'});
  assert.equal(await ex.locator('.chain-metric-no').innerText(),'Unavailable');
  assert.ok(await card.getByText(/needs entity clustering/).first().isVisible(),'the reason is shown');
  assert.ok(await card.locator('.chain-metric-ok').count()>=1,'available metrics are marked');
  assert.ok(await page.getByText('MVRV Z-Score · Bitcoin').isVisible(),'the metric draws a titled chart');
  const delta=page.locator('.chart-delta').first();await delta.waitFor();
  assert.equal(await delta.innerText(),'−0.1','a z-score changes in absolute terms, not percent');
}finally{await browser?.close();server.close()}
