// Answer feedback in the chat: Helpful sends an up vote for the turn; Not helpful asks what went wrong, refuses to
// send without it, and sends the reason with the turn's trace id. Desktop and phone width. Fixture server; real client.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const votes=[];let turn=0;
const server=createServer(async(req,res)=>{
  if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(chat)}
  if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
  if(req.url==='/mcp-app-host.js'){res.setHeader('content-type','text/javascript');return res.end('')}
  if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end('{"threads":[],"errors":[]}')}
  if(req.url==='/feedback'){let b='';for await(const c of req)b+=c;votes.push(JSON.parse(b));res.setHeader('content-type','application/json');return res.end('{}')}
  if(req.url==='/ask'){for await(const c of req);turn++;res.writeHead(200,{'content-type':'application/x-ndjson'});for(const e of [{type:'trace',id:`trace-${turn}`},{type:'gate',decision:'answer'},{type:'answer',text:`Answer number ${turn}.`},{type:'done'}])res.write(JSON.stringify(e)+'\n');return res.end()}
  res.writeHead(200,{'content-type':'text/html'});res.end(html);
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));let browser;
try{
  browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
  for(const width of [1000,390]){
    votes.length=0;turn=0;
    const page=await browser.newPage({viewport:{width,height:1000}});page.setDefaultTimeout(8000);const errors=[];page.on('pageerror',e=>errors.push(e.message));
    await page.goto(`http://127.0.0.1:${server.address().port}/`);
    await page.getByLabel('Research question').fill('Is BTC funding rich?');await page.getByRole('button',{name:'Send'}).click();
    await page.getByText('Answer number 1.').waitFor();
    await page.getByRole('button',{name:'Helpful',exact:true}).click();
    await page.getByText('Thanks, noted.').waitFor();
    assert.deepEqual(votes,[{trace_id:'trace-1',vote:'up'}]);
    await page.getByLabel('Research question').fill('And ETH?');await page.getByRole('button',{name:'Send'}).click();
    await page.getByText('Answer number 2.').waitFor();
    await page.getByRole('button',{name:'Not helpful',exact:true}).click();
    const reason=page.getByLabel('What went wrong?');
    await page.locator('.answer-feedback form button').last().click();
    assert.equal(votes.length,1,'no down vote without a reason');
    await reason.fill('used the wrong venue');await reason.press('Enter');
    await page.getByText('Thanks. That goes into how the desk improves.').waitFor();
    assert.deepEqual(votes[1],{trace_id:'trace-2',vote:'down',reason:'used the wrong venue'});
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth>window.innerWidth+1),false,`no sideways scroll at ${width}`);
    assert.deepEqual(errors,[]);
    await page.close();
  }
  console.log('answer feedback browser: ok');
}finally{await browser?.close();server.close()}
