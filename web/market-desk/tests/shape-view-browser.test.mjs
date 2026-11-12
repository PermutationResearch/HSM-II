// Shape views (owner, 2026-11-10): a result with no renderer of its own gets a json-render visual chosen from the
// shape of its rows, never by the model. The same contract draws a THELMA-shaped ranking and a Pinechart-shaped
// threshold study; only the rows and column names differ. The person picks the measure or the table, the result's
// gaps show as a status line, and the evidence id lands in the footer. Fixtures keep the real field layouts of those
// results with made-up values. Real client, desktop width.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium,launchOptions} from './playwright-env.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const day=Date.parse('2026-08-01T00:00:00Z')/1000;
// A ranked panel (THELMA's targets layout): labelled rows with several measures → comparison.
const ranking={kind:'fixture_ranking',source:'Fixture panel',observed_at:day,targets:['MU','NVDA','AMD','TSM','AVGO'].map((symbol,i)=>({rank:i+1,symbol,bucket:i<2?'core':'satellite',is_core:i<2?1:0,expected_return_pct:[4.2,3.1,2.4,1.9,-0.6][i],company_score:[71,64,58,55,40][i]}))};
// A threshold study (Pinechart's research comparison layout): an ordered index with nested train/holdout measures → series.
const study={kind:'fixture_study',product:'pinechart',result:{rows:[0.1,0.2,0.3,0.4].map((threshold,i)=>({threshold,train:{mean:[-1.2,0.4,1.1,0.8][i],samples:[40,31,22,14][i]},holdout:{mean:[-0.9,0.2,0.6,0.1][i],samples:[12,9,7,5][i]}}))},errors:[{source:'replay',error:'one market missing'}],has_more:true};
// A dated metric series (Coin Metrics' layout): time plus a nested values object → series, with OHLC elsewhere absent.
const metrics={kind:'fixture_metrics',source:'Fixture metrics',observed_at:day+30*86400,rows:Array.from({length:30},(_,i)=>({time:new Date((day+i*86400)*1000).toISOString(),values:{AdrActCnt:800000+i*1000,TxCnt:400000-i*500}}))};
const events=[{type:'evidence',name:'fixture_panel',data:ranking},{type:'evidence_ref',name:'fixture_panel',evidence_id:'ev_rank01'},{type:'evidence',name:'fixture_study',data:study},{type:'evidence_ref',name:'fixture_study',evidence_id:'ev_study01'},{type:'evidence',name:'fixture_metrics',data:metrics},{type:'answer',text:'Three results.'}];
const server=createServer(async(req,res)=>{
  if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(chat)}
  if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
  if(req.url==='/mcp-app-host.js'){res.setHeader('content-type','text/javascript');return res.end('')}
  if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end('{"threads":[],"errors":[]}')}
  if(req.url==='/ask'){for await(const c of req);res.writeHead(200,{'content-type':'application/x-ndjson'});for(const e of events)res.write(JSON.stringify(e)+'\n');return res.end()}
  res.writeHead(200,{'content-type':'text/html'});res.end(html);
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));
let browser;
try {
  browser=await chromium.launch(launchOptions({headless:true}));
  const page=await browser.newPage({viewport:{width:1280,height:900}});
  const errors=[];page.on('pageerror',e=>errors.push(e.message));
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  await page.getByLabel('Research question').fill('Show the three fixture results');await page.getByRole('button',{name:'Send'}).click();
  await page.locator('.answer').last().getByText('Three results').waitFor();
  const views=page.locator('.shape-view');await views.nth(2).waitFor();
  const shapes=await views.evaluateAll(n=>n.map(v=>v.dataset.shape));
  assert.deepEqual(shapes,['comparison','series','series'],'the shape comes from the rows: labelled measures, an ordered index, a time column');
  const cardText=i=>views.nth(i).innerText();
  assert.match(await cardText(0),/Expected return %/,'the comparison draws the telling measure and names it readably');
  const chips0=await views.nth(0).locator('.shape-chips').innerText();
  assert.doesNotMatch(chips0,/\brank\b/i,'a rank column is an id, not a measure');
  assert.doesNotMatch(chips0,/is core/i,'a 0/1 column is a flag, not a measure (2026-11-12: is_stock was drawn)');
  assert.equal(await views.nth(0).locator('select').count(),0,'measures are chips, not a native select');
  assert.match(await cardText(1),/threshold 0\.1/,'the study is ordered by its threshold index');
  assert.match(await cardText(1),/1 source error · more rows exist than shown/,'the result\'s own gaps show as a status line');
  assert.match(await cardText(0),/5 rows from targets · evidence ev_rank01/,'the footer names the rows and the evidence id');
  assert.match(await cardText(1),/evidence ev_study01/);
  // One contract for both products: the same json-render card, only rows and labels differ.
  const kinds=await views.evaluateAll(n=>n.map(v=>v.querySelector('.shape-stage')?.firstElementChild?.className||''));
  assert.equal(new Set(kinds.slice(0,2)).size,1,`both products render through the same component: ${kinds}`);
  // The person picks the measure, then the table; the model is never asked.
  await views.nth(1).locator('.shape-chip[data-measure="holdout.mean"]').click();
  assert.match(await cardText(1),/Holdout mean/);
  assert.equal(await views.nth(1).locator('.shape-chip[data-measure="holdout.mean"]').getAttribute('aria-pressed'),'true');
  await views.nth(1).locator('.shape-chip[data-measure="__table"]').click();
  assert.equal(await views.nth(1).getAttribute('data-shape'),'table');
  assert.match(await cardText(1),/holdout\.samples/,'the table shows every column');
  await views.nth(2).locator('.shape-chip[data-measure="values.TxCnt"]').click();
  assert.match(await cardText(2),/Values TxCnt/);
  assert.equal(await views.nth(2).getAttribute('data-trend'),'down','a series is tinted by its change (TxCnt falls)');
  assert.deepEqual(errors,[],'no page errors');
  console.log('shape views: ok');
} finally { await browser?.close(); server.close(); }
