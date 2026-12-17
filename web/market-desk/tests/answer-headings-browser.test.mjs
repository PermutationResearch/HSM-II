// Markdown headings in an answer (2026-11-11): a pump.fun answer showed "## pump.fun right now" and "## Limits" with the
// hashes, because the answer renderer knew paragraphs, lists and tables but not headings. A heading line becomes a
// heading; a hash inside a sentence stays text. Fixture server; real client.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const answer='## pump.fun right now\nTrending coins are mostly graduated.\n\n### On **graduations**\n- The board ranks by volume.\n\nIssue #12 stays as written.';
const server=createServer(async(req,res)=>{
  if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(chat)}
  if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
  if(req.url==='/mcp-app-host.js'){res.setHeader('content-type','text/javascript');return res.end('')}
  if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end('{"threads":[],"errors":[]}')}
  if(req.url==='/ask'){for await(const c of req);res.writeHead(200,{'content-type':'application/x-ndjson'});for(const e of [{type:'answer',text:answer},{type:'done'}])res.write(JSON.stringify(e)+'\n');return res.end()}
  res.writeHead(200,{'content-type':'text/html'});res.end(html);
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));let browser;
try{
  browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
  const page=await browser.newPage({viewport:{width:1000,height:900}});page.setDefaultTimeout(8000);const errors=[];page.on('pageerror',e=>errors.push(e.message));
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  await page.getByLabel('Research question').fill('whats trending on pump.fun');await page.getByRole('button',{name:'Send'}).click();
  const box=page.locator('.answer').last();await box.getByText('Trending coins are mostly graduated.').waitFor();
  assert.deepEqual(await box.locator('.answer-heading').allTextContents(),['pump.fun right now','On graduations'],'heading lines become headings, with inline bold kept');
  assert.equal(await box.locator('.answer-heading strong').count(),1);
  assert.doesNotMatch(await box.innerText(),/^#{1,6}\s/m,'no line starts with hashes');
  assert.match(await box.innerText(),/Issue #12 stays as written\./,'a hash inside a sentence stays text');
  assert.deepEqual(errors,[]);
  console.log('answer headings browser: ok');
}finally{await browser?.close();server.close()}
