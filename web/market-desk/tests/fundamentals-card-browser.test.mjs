// Live review fixes, 2026-11-13: fundamentals get a card of their own (the generic view drew NVDA's flat dividends),
// the funding card names Bybit properly, and a cited operating cash flow is shown compact like revenue (the price
// test matched "low" inside "flow" and left 50344000000 raw). Fixture server; real client.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium,launchOptions} from './playwright-env.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const q=(value,unit,period_end)=>({value,unit,period_end,filed:'2026-05-20'});
const fundamentals={kind:'fundamentals_snapshot',source:'SEC EDGAR company facts (XBRL)',symbol:'NVDA',company:'NVIDIA CORP (NVDA)',as_of:'2026-06-01',latest_filing_used:'2026-05-20',
  fields:{revenue:{quarter:q(81615000000,'USD','2026-04-26'),fiscal_year:q(215938000000,'USD','2026-01-25')},eps_diluted:{quarter:q(2.39,'USD/shares','2026-04-26'),fiscal_year:q(4.9,'USD/shares','2026-01-25')},operating_cash_flow:{quarter:q(50344000000,'USD','2026-04-26'),fiscal_year:null},equity:q(195474000000,'USD','2026-04-26'),shares_outstanding:q(24200000000,'shares','2026-05-15')},
  corporate_actions:{dividends:[],dividend_count_ttm:4,dividends_ttm:0.04,splits:[{date:'2024-06-10',ratio:'10:1'}]}};
const funding={kind:'perp_funding',venue:'bybit',source:'Bybit public funding history',symbol:'BTCUSDT',interval_hours:8,current:{time:1794528000,rate:0.0001},mean_annualized:0.0725,history:[{time:1794470400,rate:0.00006},{time:1794499200,rate:0.00008},{time:1794528000,rate:0.0001}]};
const answer='Operating cash flow was 50344000000 (get_fundamentals: fields.operating_cash_flow.quarter.value) USD and revenue 81615000000 (get_fundamentals: fields.revenue.quarter.value) USD.';
const server=createServer(async(req,res)=>{
  if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(chat)}
  if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
  if(req.url==='/mcp-app-host.js'){res.setHeader('content-type','text/javascript');return res.end('')}
  if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end('{"threads":[],"errors":[]}')}
  if(req.url==='/ask'){for await(const c of req);res.writeHead(200,{'content-type':'application/x-ndjson'});for(const e of [{type:'evidence',name:'get_fundamentals',data:fundamentals},{type:'evidence',name:'get_funding',data:funding},{type:'answer',text:answer},{type:'done'}])res.write(JSON.stringify(e)+'\n');return res.end()}
  res.writeHead(200,{'content-type':'text/html'});res.end(html);
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));let browser;
try{
  browser=await chromium.launch(launchOptions({headless:true}));
  const page=await browser.newPage({viewport:{width:1100,height:900}});const errors=[];page.on('pageerror',e=>errors.push(e.message));
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  await page.getByLabel('Research question').fill('NVDA fundamentals as of June 1');await page.getByRole('button',{name:'Send'}).click();
  await page.locator('.answer').last().getByText('Operating cash flow').waitFor();
  const card=page.locator('.card').filter({hasText:'Fundamentals · NVIDIA CORP (NVDA)'});
  const text=await card.innerText();
  assert.match(text,/As of 2026-06-01 · only figures filed by then · latest filing used 2026-05-20/);
  assert.match(text,/Revenue\s+\$81\.61B\s+\$215\.9B/);
  assert.match(text,/Diluted EPS\s+2\.39\s+4\.90/);
  assert.match(text,/Shares outstanding\s+24\.2B\s+2026-05-15/);
  assert.match(text,/Dividends, last 12 months: \$0\.04 over 4 payments · Splits: 10:1 \(2024-06-10\)/);
  assert.equal(await card.locator('svg').count(),0,'no flat chart');
  assert.match(await page.locator('.card').filter({hasText:'recorded funding'}).first().innerText(),/^Bybit · BTCUSDT recorded funding/m,'the venue is named, not lowercased');
  const cited=await page.locator('.answer').last().locator('.cited').allInnerTexts();
  assert.deepEqual(cited,['50.34B','81.61B'],'operating cash flow is compact like revenue');
  assert.deepEqual(errors,[]);
  console.log('fundamentals card browser: ok');
}finally{await browser?.close();server.close()}
