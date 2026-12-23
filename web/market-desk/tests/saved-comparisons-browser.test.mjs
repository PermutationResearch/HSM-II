// Saved comparisons read as a list (2026-11-09, owner's screenshot): one compact row per run with its product and
// date, opened inline under its row as the one comparison card, with no second tab row around it and PDF export in
// the card's action row. Equity and drawdown tabs appear only when a settled portfolio exists. An answer saved before
// claim-level checking ("I could not verify the model's numerical summary…") reads as a quiet note, not a filled
// answer bubble. Fixture server; real client.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const ID='37bdd6b0-29b3-456e-82cb-c3d1ddea20d4',created=Math.floor(new Date(new Date().getFullYear(),10,6,20,28,56).getTime()/1000);
const list={comparisons:[{id:ID,product:'trenches',question:'NVDA: compare pool_quote_gap_bps rules',created_at:created},{id:'4a1f0c2e-1b2c-4d5e-8f90-123456789abc',product:'trenches',question:'NVDA: compare pool_quote_gap_bps around 0',created_at:created-181}]};
const record={id:ID,product:'trenches',question:'NVDA: compare pool_quote_gap_bps rules',created_at:created,request:{features:[{id:'pool_quote_gap_bps'}],split:created-86400*3,holdout_end:created},result:{schema:'research-comparison/v1',note:'Exploratory results.',check:{outcome:{unit:'modeled_return_pct',description:'Modeled return after pool fee.'},costs:{description:'Pool fee included.'}},alternatives:[{name:'pool_quote_gap_bps <= 0',score:{rule:[{id:'pool_quote_gap_bps',op:'<=',value:0}],holdout:{mean:0.065,median:0.04,positive_rate:0.67,samples:3,eligible:4,positive_count:2}}},{name:'pool_quote_gap_bps > 0',score:{rule:[{id:'pool_quote_gap_bps',op:'>',value:0}],holdout:{mean:-1.44,median:-1.44,positive_rate:0,samples:1,eligible:4,positive_count:0}}}]}};
const LEGACY='I could not verify the model’s numerical summary. Check the tool results above for exact values and any errors.';
const opened=[];
const server=createServer(async(req,res)=>{
  if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(chat)}
  if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
  if(req.url==='/mcp-app-host.js'){res.setHeader('content-type','text/javascript');return res.end('')}
  if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end('{"threads":[],"errors":[]}')}
  if(req.url===`/comparison/${ID}`){opened.push(ID);res.setHeader('content-type','application/json');return res.end(JSON.stringify(record))}
  if(req.url==='/ask'){for await(const c of req);res.writeHead(200,{'content-type':'application/x-ndjson'});for(const e of [{type:'evidence',name:'list_research_comparisons',data:list},{type:'answer',text:LEGACY},{type:'done'}])res.write(JSON.stringify(e)+'\n');return res.end()}
  res.writeHead(200,{'content-type':'text/html'});res.end(html);
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));let browser;
try{
  browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
  const page=await browser.newPage({viewport:{width:1000,height:900},locale:'en-US'});page.setDefaultTimeout(6000);
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  await page.getByLabel('Research question').fill('Open my saved NVDA comparison.');await page.getByLabel('Research question').press('Enter');
  const saved=page.locator('.card',{has:page.getByRole('heading',{name:'Saved comparisons'})});await saved.waitFor();
  const rows=saved.locator('.saved-row');assert.equal(await rows.count(),2,'one row per saved run');
  assert.equal(await saved.getByRole('button',{name:'Open',exact:true}).count(),0,'no separate Open buttons under each run');
  assert.deepEqual(await rows.locator('.saved-title').allInnerTexts(),['NVDA: compare pool quote gap bps rules','NVDA: compare pool quote gap bps around 0'],'titles are readable');
  assert.match(await rows.first().locator('.saved-meta').innerText(),/^Trenches · Nov 6, 8:28\s?PM$/,'product and a short date sit on the row');
  const box=await rows.first().boundingBox();assert.ok(box.height<=44,`a row is one compact line (${box.height}px)`);
  const row=page.getByRole('button',{name:'Open NVDA: compare pool quote gap bps rules'});assert.equal(await row.getAttribute('aria-expanded'),'false');
  await row.click();const body=saved.locator('.saved-body').first();await body.getByRole('heading',{name:'Strategy comparison'}).waitFor();
  assert.equal(await row.getAttribute('aria-expanded'),'true','the row reports that it is open');
  assert.equal(await page.locator('.jr-controls').count(),0,'no second tab row wraps the card');
  assert.deepEqual(await body.locator('.cmp-tabs button').allInnerTexts(),['Evidence graph','Lineage','Window review','Outcome map'],'without a settled portfolio the card offers no equity or drawdown tab');
  assert.equal(await body.getByText(/unavailable: no portfolio/).count(),0,'no tab exists only to say it is unavailable');
  const pdf=body.locator('.cmp-actions').getByRole('link',{name:'Export PDF'});assert.equal(await pdf.count(),1,'PDF export sits in the card action row');assert.ok((await pdf.getAttribute('href')).endsWith(`/comparison/${ID}/pdf`),'PDF export links this comparison');
  await row.click();assert.ok(await body.isHidden(),'a second click folds the comparison away');await row.click();assert.ok(await body.isVisible(),'and reopens it');assert.equal(opened.length,1,'reopening does not refetch');
  const held=page.locator('#messages .answer').last();await held.waitFor();
  assert.equal(await held.getByText('I could not verify',{exact:false}).count(),0,'the legacy sentence is not shown as an answer');
  assert.match(await held.innerText(),/^The written summary was held back/,'it reads as a held-back note');
  assert.equal(await held.evaluate(e=>getComputedStyle(e).backgroundColor),'rgba(0, 0, 0, 0)','the note has no answer bubble');
}finally{await browser?.close();server.close()}
