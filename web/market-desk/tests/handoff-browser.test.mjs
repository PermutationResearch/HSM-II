// A handoff in the chat: the card lists the open questions and stances with their evidence, and Continue opens the new
// conversation, whose next question is sent with the packet's thread id. Fixture server; real client.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const packet={schema:'research-handoff/v1',id:'pk-1',kind:'handoff',reason:'context threshold',from_thread:'x',to_thread:'aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee',open_questions:['Does the funding gap persist?'],stances:[{statement:'Hyperliquid funding sits above Binance',evidence_ids:['ev_0123456789abcdef']}],receipts:[{id:'ev_0123456789abcdef',tool:'get_funding',args:{}}],watches:[],hypotheses:[],pins:[],author_error:null};
const bodies=[];
const server=createServer(async(req,res)=>{
  if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(chat)}
  if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
  if(req.url==='/mcp-app-host.js'){res.setHeader('content-type','text/javascript');return res.end('')}
  if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end('{"threads":[],"errors":[]}')}
  if(req.url==='/ask'){let b='';for await(const c of req)b+=c;bodies.push(JSON.parse(b));res.writeHead(200,{'content-type':'application/x-ndjson'});const ev=bodies.length===1?[{type:'answer',text:'Long thread answer.'},{type:'handoff',packet},{type:'done'}]:[{type:'answer',text:'Continuing.'},{type:'done'}];return res.end(ev.map(e=>JSON.stringify(e)).join('\n')+'\n')}
  res.writeHead(200,{'content-type':'text/html'});res.end(html);
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));let browser;
try{
  browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
  const page=await browser.newPage({viewport:{width:1000,height:1200}});page.setDefaultTimeout(8000);await page.goto(`http://127.0.0.1:${server.address().port}/`);
  await page.getByLabel('Research question').fill('Is BTC funding rich?');await page.getByRole('button',{name:'Send'}).click();
  await page.getByText('Long thread answer.').waitFor();
  await page.evaluate(()=>document.querySelectorAll('details.work-row').forEach(d=>{d.open=true}));
  const card=page.locator('.card').filter({has:page.getByRole('heading',{name:'Continuing in a fresh conversation'})});
  assert.match(await card.innerText(),/1 open question, 1 stance with evidence, 1 receipts[\s\S]*Does the funding gap persist\?[\s\S]*Hyperliquid funding sits above Binance\s+ev_0123456789abcdef/);
  const first=bodies[0].thread_id;
  await card.getByRole('button',{name:'Continue in the new conversation'}).click();
  await page.getByLabel('Research question').fill('Where were we?');await page.getByRole('button',{name:'Send'}).click();
  await page.getByText('Continuing.').waitFor();
  assert.equal(bodies[1].thread_id,packet.to_thread,'the continuation is the packet\'s thread');
  assert.notEqual(first,packet.to_thread);
  assert.equal(bodies[1].history.length,0,'the new conversation does not resend the old transcript');
  console.log('handoff browser: ok');
}finally{await browser?.close();server.close()}
