// Incomplete turn receipt (owner, 2026-11-12): a turn whose question named Hyperliquid and Bybit but read only
// Hyperliquid ends with a typed remainder. The client shows what is held and what is missing, and Resume asks for the
// missing read against the held handle. Fixture server; real client.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium,launchOptions} from './playwright-env.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const remainder={status:'incomplete',question:'Do the Hyperliquid premium and the Bybit lag persist?',held:[{evidence_id:'ev_00000000000000a1',venue:'hyperliquid',tool:'get_funding',as_of:'2026-11-12T08:00:00.000Z'}],missing:[{venue:'bybit',tool:'get_funding',args:{symbol:'BTC',venue:'bybit'},as_of:'2026-11-12T08:00:00.000Z'}],reason:'time_budget'};
const asked=[];
const server=createServer(async(req,res)=>{
  if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(chat)}
  if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
  if(req.url==='/mcp-app-host.js'){res.setHeader('content-type','text/javascript');return res.end('')}
  if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end('{"threads":[],"errors":[]}')}
  if(req.url==='/ask'){let body='';for await(const c of req)body+=c;asked.push(JSON.parse(body).question);res.writeHead(200,{'content-type':'application/x-ndjson'});
    for(const e of [{type:'answer',text:'Hyperliquid funding is above its history mean.'},{type:'incomplete',remainder},{type:'done'}])res.write(JSON.stringify(e)+'\n');return res.end()}
  res.writeHead(200,{'content-type':'text/html'});res.end(html);
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));let browser;
try{
  browser=await chromium.launch(launchOptions({headless:true}));
  const page=await browser.newPage({viewport:{width:1000,height:900}});const errors=[];page.on('pageerror',e=>errors.push(e.message));
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  await page.getByLabel('Research question').fill(remainder.question);await page.getByRole('button',{name:'Send'}).click();
  const card=page.locator('.remainder-card');await card.waitFor();
  assert.match(await card.innerText(),/Comparison needs more data[\s\S]*Still needed: Bybit/);
  await card.getByText('Coverage details',{exact:true}).click();
  assert.match(await card.innerText(),/Available · Hyperliquid · ev_00000000000000a1/);
  assert.match(await card.innerText(),/Missing · Bybit · get_funding\(symbol: BTC, venue: bybit\)/);
  await card.getByRole('button',{name:'Fetch missing data'}).click();
  for(let i=0;i<40&&asked.length<2;i++)await page.waitForTimeout(50);
  assert.equal(asked.length,2,'Resume sends a follow-up');
  assert.match(asked[1],/^Resume: read Bybit and compare with ev_00000000000000a1 for: Do the Hyperliquid premium/);
  assert.deepEqual(errors,[]);
  console.log('incomplete receipt browser: ok');
}finally{await browser?.close();server.close()}
