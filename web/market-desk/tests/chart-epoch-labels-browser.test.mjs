// A chart whose labels are epoch times reads them as dates (2026-11-09, found running user-style chats): the model
// passed candle times as labels and the axis showed "1793606400". Fixture server; real client and registry.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const start=1793606400,rows=Array.from({length:8},(_,i)=>({label:String(start+i*86400),value:78000-i*500}));
const server=createServer(async(req,res)=>{
  if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(chat)}
  if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
  if(req.url==='/mcp-app-host.js'){res.setHeader('content-type','text/javascript');return res.end('')}
  if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end('{"threads":[],"errors":[]}')}
  if(req.url==='/ask'){for await(const c of req);res.writeHead(200,{'content-type':'application/x-ndjson'});for(const e of [{type:'visual_data',data:{kind:'time_series',title:'BTC perpetual price, past week',unit:'USD',source:'Hyperliquid candles',rows}},{type:'answer',text:'Here is the week.'},{type:'done'}])res.write(JSON.stringify(e)+'\n');return res.end()}
  res.writeHead(200,{'content-type':'text/html'});res.end(html);
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));let browser;
try{
  browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
  const page=await browser.newPage({viewport:{width:1000,height:900}});page.setDefaultTimeout(6000);
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  await page.getByLabel('Research question').fill('Show BTC this week');await page.getByLabel('Research question').press('Enter');
  await page.getByText('Here is the week.').waitFor();await page.waitForTimeout(400);
  const labels=await page.locator('#messages .plot-label').evaluateAll(es=>es.map(e=>e.textContent));
  assert.ok(labels.length>=2,`the chart draws its axis labels (${labels.join(' | ')})`);
  assert.ok(!labels.some(l=>/^\d{10}$/.test(l.trim())),`no raw epoch seconds on the axis (${labels.join(' | ')})`);
  assert.ok(labels.some(l=>/Nov 2, 2026/.test(l))&&labels.some(l=>/Nov 9, 2026/.test(l)),`the first and last labels read as dates (${labels.join(' | ')})`);
}finally{await browser?.close();server.close()}
