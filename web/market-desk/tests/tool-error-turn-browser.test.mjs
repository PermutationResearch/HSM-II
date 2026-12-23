// A failed tool call does not fail the turn (2026-11-11). A Claude follow-up had one zoom_evidence call fail ("nothing at
// min"), recovered and answered in full, and the chat still ended it with "Could not complete this request: Research
// returned an error": every error event counted as fatal. The server sends done only when a turn succeeds, so a turn
// that ends with done is complete; its tool failure stays visible inline. A turn that errors without done still fails.
// Fixture server; real client.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const TURNS={
  recovered:[{type:'tool_progress',id:'t1',label:'Zooming into evidence',status:'failed'},{type:'error',text:'zoom_evidence failed: nothing at min'},{type:'answer',text:'INIT trades below its oracle.'},{type:'done'}],
  fatal:[{type:'error',text:'Research could not complete: the model is unavailable'}],
};
let next='recovered';
const server=createServer(async(req,res)=>{
  if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(chat)}
  if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
  if(req.url==='/mcp-app-host.js'){res.setHeader('content-type','text/javascript');return res.end('')}
  if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end('{"threads":[],"errors":[]}')}
  if(req.url==='/ask'){for await(const c of req);res.writeHead(200,{'content-type':'application/x-ndjson'});for(const e of TURNS[next])res.write(JSON.stringify(e)+'\n');return res.end()}
  res.writeHead(200,{'content-type':'text/html'});res.end(html);
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));let browser;
try{
  browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
  const page=await browser.newPage({viewport:{width:1000,height:1000}});page.setDefaultTimeout(8000);const errors=[];page.on('pageerror',e=>errors.push(e.message));
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  const ask=async q=>{await page.getByLabel('Research question').fill(q);await page.getByRole('button',{name:'Send'}).click();await page.getByRole('button',{name:'Send'}).waitFor()};
  next='recovered';await ask('why is the most negative one so negative');
  await page.getByText('INIT trades below its oracle.').waitFor();
  assert.ok(await page.getByText('zoom_evidence failed: nothing at min').isVisible(),'the tool failure stays visible');
  assert.equal(await page.getByText(/Could not complete this request/).count(),0,'a turn that ended with done is not reported as failed');
  next='fatal';await ask('and the second most negative?');
  await page.getByText(/Could not complete this request/).waitFor();
  assert.deepEqual(errors,[]);
  console.log('tool error turn browser: ok');
}finally{await browser?.close();server.close()}
