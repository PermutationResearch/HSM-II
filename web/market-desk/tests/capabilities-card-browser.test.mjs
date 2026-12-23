// The capability card (2026-11-13): each area with one-click example questions; clicking one asks it.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium,launchOptions} from './playwright-env.mjs';
import {createCapabilities} from '../research/capabilities.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const data=createCapabilities().handler(),asked=[];
const server=createServer(async(req,res)=>{
  if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(chat)}
  if(req.url==='/research-registry.js'||req.url==='/mcp-app-host.js'){res.setHeader('content-type','text/javascript');return res.end('')}
  if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end('{"threads":[],"errors":[]}')}
  if(req.url==='/ask'){let body='';for await(const c of req)body+=c;asked.push(JSON.parse(body).question);res.writeHead(200,{'content-type':'application/x-ndjson'});for(const e of [{type:'evidence',name:'desk_capabilities',data},{type:'answer',text:'Here is what I can do.'},{type:'done'}])res.write(JSON.stringify(e)+'\n');return res.end()}
  res.writeHead(200,{'content-type':'text/html'});res.end(html);
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));let browser;
try{
  browser=await chromium.launch(launchOptions({headless:true}));
  const page=await browser.newPage({viewport:{width:1100,height:900}});const errors=[];page.on('pageerror',e=>errors.push(e.message));
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  await page.getByLabel('Research question').fill('whats this capable of doing ?');await page.getByRole('button',{name:'Send'}).click();
  const card=page.locator('.card').filter({hasText:'What this desk can do'});await card.waitFor();
  assert.equal(await card.locator('.caps-area').count(),data.areas.length);
  await card.getByRole('button',{name:'How volatile is NVDA right now?'}).click();
  for(let i=0;i<40&&asked.length<2;i++)await page.waitForTimeout(50);
  assert.deepEqual(asked,['whats this capable of doing ?','How volatile is NVDA right now?'],'an example chip asks its question');
  assert.deepEqual(errors,[]);
  console.log('capabilities card browser: ok');
}finally{await browser?.close();server.close()}
