// Held-back claims read as one quiet line (2026-11-09, owner's screenshot): when the claim check removes sentences and
// table rows, the answer shows no repeated "(A statement was removed…)" notes, no table left with only its header, and
// one footnote at the end with the count. Fixture server; real client.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const NOTE='(A statement was removed: its figures could not be verified against the tool results.)';
const text=`${NOTE} Ranked by posted liquidity; prices are indicative quotes.\n\n| Market | Yes bid / ask | Liquidity |\n|---|---|---|\n${NOTE}\n${NOTE}\n${NOTE}\n\nNo Kalshi lookup was done.\n\n**State**\n- subject: unemployment prediction markets\n${NOTE}\n- pair compared: no`;
const server=createServer(async(req,res)=>{
  if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(chat)}
  if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
  if(req.url==='/mcp-app-host.js'){res.setHeader('content-type','text/javascript');return res.end('')}
  if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end('{"threads":[],"errors":[]}')}
  if(req.url==='/ask'){for await(const c of req);res.writeHead(200,{'content-type':'application/x-ndjson'});for(const e of [{type:'answer',text},{type:'done'}])res.write(JSON.stringify(e)+'\n');return res.end()}
  res.writeHead(200,{'content-type':'text/html'});res.end(html);
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));let browser;
try{
  browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
  const page=await browser.newPage({viewport:{width:1000,height:900}});page.setDefaultTimeout(6000);
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  await page.getByLabel('Research question').fill('Show the top Polymarket unemployment markets');await page.getByLabel('Research question').press('Enter');
  const answer=page.locator('#messages .answer').last();await answer.getByText('No Kalshi lookup was done.').waitFor();
  assert.equal(await answer.getByText('A statement was removed',{exact:false}).count(),0,'no repeated removal notes in the answer');
  assert.equal(await answer.locator('table').count(),0,'a table left without rows is dropped, header and all');
  assert.equal(await answer.locator('.answer-removed').innerText(),'5 statements were left out: their figures could not be checked against the tool results.','one footnote counts what was left out');
  assert.deepEqual(await answer.locator('li').allInnerTexts(),['subject: unemployment prediction markets','pair compared: no'],'the list keeps its real items in order');
  assert.match(await answer.locator('p').first().innerText(),/^Ranked by posted liquidity/,'the text that survived reads normally');
}finally{await browser?.close();server.close()}
