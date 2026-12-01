// Client fixes from the 15-chat live test (2026-11-09): the same options position priced twice in one turn shows one
// card; a table the model wrote with tabs renders as a table; Coin Metrics series and chain TVL draw charts instead of
// a generic card titled after the tool. Fixture server; real client.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';
import {thalexTools} from '../research/thalex-options.mjs';
import {market,NOW} from './thalex-fixture.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const pay=Object.fromEntries(thalexTools(market(),{now:()=>NOW}).map(t=>[t.name,t.handler])).options_payoff;
const legs=[{type:'call',strike:100000},{type:'put',strike:100000}],first=await pay({legs}),second=await pay({legs});
const day=t=>`2026-11-0${t}T00:00:00.000000000Z`;
const events=[
  {type:'evidence',name:'options_payoff',data:first},{type:'evidence',name:'options_payoff',data:second},
  {type:'evidence',name:'get_free_crypto_metrics',data:{kind:'coinmetrics',source:'Coin Metrics Community API',asset:'btc',metrics:['AdrActCnt'],rows:[1,2,3,4].map(i=>({time:day(i),values:{AdrActCnt:600000+i*1000}})),note:'Community data.'}},
  {type:'evidence',name:'get_free_chain_tvl',data:{kind:'chain_tvl',source:'DefiLlama',chain:'Ethereum',rows:[1,2,3].map(i=>({time:1794000000+i*86400,tvl_usd:6e10+i*1e8})),note:'Daily TVL.'}},
  {type:'answer',text:'Top targets:\nStock\tExpected\tVerdict\nAAPL\t15.55%\tAdd\nMETA\t4.90%\tNo Trade\nDone.'},{type:'done'}];
const server=createServer(async(req,res)=>{
  if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(chat)}
  if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
  if(req.url==='/mcp-app-host.js'){res.setHeader('content-type','text/javascript');return res.end('')}
  if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end('{"threads":[],"errors":[]}')}
  if(req.url==='/ask'){for await(const c of req);res.writeHead(200,{'content-type':'application/x-ndjson'});for(const e of events)res.write(JSON.stringify(e)+'\n');return res.end()}
  res.writeHead(200,{'content-type':'text/html'});res.end(html);
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));let browser;
try{
  browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
  const page=await browser.newPage({viewport:{width:1000,height:1000},locale:'en-US'});page.setDefaultTimeout(6000);
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  await page.getByLabel('Research question').fill('Price a straddle, then show BTC active addresses and Ethereum TVL');await page.getByLabel('Research question').press('Enter');
  await page.locator('#messages .answer').getByText('Done.').waitFor();
  assert.equal(await page.locator('.options-card').count(),1,'the same position priced twice shows one card');
  assert.equal(await page.getByText(/^Get free crypto metrics$|^Get free chain tvl$/).count(),0,'no generic card titled after the tool');
  assert.ok(await page.getByText('Coin Metrics · BTC · Active addresses').isVisible(),'Coin Metrics draws a titled chart');
  assert.ok(await page.getByText('Ethereum chain TVL').isVisible(),'chain TVL draws a chart');
  const table=page.locator('#messages .answer table');
  assert.equal(await table.count(),1,'the tab-written table renders as a table');
  assert.deepEqual(await table.locator('th').allInnerTexts(),['Stock','Expected','Verdict']);
  assert.equal(await table.locator('tbody tr').count(),2);
  assert.equal(await page.locator('#messages .answer').getByText(/\t/).count(),0,'no raw tabs left in the answer');
}finally{await browser?.close();server.close()}
