// Market rows fit their card (2026-11-09, live Fed-cut chat): the probability column was a fixed 35 px, so "0.45%"
// pushed every Polymarket row 6 px past the card. The column now grows to its value. Desktop and phone widths.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const market={kind:'polymarket',source:'Polymarket Gamma',observed_at:1794240000,note:'Indicative prices.',events:[{title:'Fed Decision in December?',markets:[
  {question:'Will the Fed decrease interest rates by 50+ bps after the December 2026 meeting?',outcomes:[{label:'Yes',price:0.0045},{label:'No',price:0.9955}]},
  {question:'Will the Fed decrease interest rates by 25 bps after the December 2026 meeting?',outcomes:[{label:'Yes',price:0.0105},{label:'No',price:0.9895}]}]}]};
const server=createServer(async(req,res)=>{
  if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(chat)}
  if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
  if(req.url==='/mcp-app-host.js'){res.setHeader('content-type','text/javascript');return res.end('')}
  if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end('{"threads":[],"errors":[]}')}
  if(req.url==='/ask'){for await(const c of req);res.writeHead(200,{'content-type':'application/x-ndjson'});for(const e of [{type:'market',data:market},{type:'answer',text:'Done.'},{type:'done'}])res.write(JSON.stringify(e)+'\n');return res.end()}
  res.writeHead(200,{'content-type':'text/html'});res.end(html);
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));let browser;
try{
  browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
  for(const viewport of [{width:1180,height:900},{width:390,height:844}]){
    const page=await browser.newPage({viewport,locale:'en-US'});page.setDefaultTimeout(6000);
    await page.goto(`http://127.0.0.1:${server.address().port}/`);
    await page.getByLabel('Research question').fill('Odds of a Fed cut in December on Polymarket');await page.getByLabel('Research question').press('Enter');
    await page.locator('#messages .answer').getByText('Done.').waitFor();
    const rows=page.locator('.probability-row');assert.ok(await rows.count()>=2,'rows render');
    const spill=await rows.evaluateAll(rs=>rs.map(r=>r.scrollWidth-r.clientWidth));
    assert.ok(spill.every(x=>x<=1),`rows fit at ${viewport.width}px: overflow ${spill}`);
    assert.ok(await page.getByText('0.45%').first().isVisible(),'the small probability shows whole');
    await page.close();
  }
}finally{await browser?.close();server.close()}
