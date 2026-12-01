// Letter-by-letter answers (owner, 2026-11-12: "the text still is appearing weirdly ... letter by letter like omp"). A
// draft that arrives in one burst is shown a few letters per frame, so it reads like other chats; the checked answer
// then takes the draft's place. Fixture server; real client.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const draft='Funding on the majors is ordinary today, and the board shows no market paying an unusual rate in either direction across the most traded perpetuals.';
const server=createServer(async(req,res)=>{
  if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(chat)}
  if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
  if(req.url==='/mcp-app-host.js'){res.setHeader('content-type','text/javascript');return res.end('')}
  if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end('{"threads":[],"errors":[]}')}
  if(req.url==='/ask'){for await(const c of req);res.writeHead(200,{'content-type':'application/x-ndjson'});res.write(JSON.stringify({type:'answer_preview',text:draft})+'\n');
    await new Promise(r=>setTimeout(r,1500));for(const e of [{type:'answer',text:`${draft} Checked.`},{type:'done'}])res.write(JSON.stringify(e)+'\n');return res.end()}
  res.writeHead(200,{'content-type':'text/html'});res.end(html);
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));let browser;
try{
  browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
  const page=await browser.newPage({viewport:{width:1000,height:900}});page.setDefaultTimeout(8000);const errors=[];page.on('pageerror',e=>errors.push(e.message));
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  await page.evaluate(()=>{window.__lengths=[];const tick=()=>{const d=document.querySelector('[aria-label="Draft answer"]');if(d)window.__lengths.push(d.textContent.replace('Drafting…','').length);if(window.__lengths.length<240)requestAnimationFrame(tick)};requestAnimationFrame(tick)});
  await page.getByLabel('Research question').fill('is funding crazy anywhere');await page.getByRole('button',{name:'Send'}).click();
  await page.getByText('Checked.').waitFor();
  const lengths=await page.evaluate(()=>window.__lengths.filter(n=>n>0));
  const steps=new Set(lengths).size;
  assert.ok(lengths[0]<draft.length/2,`the first frame shows only the start of the draft (${lengths[0]} of ${draft.length})`);
  assert.ok(steps>=8,`the draft grew over many frames, not at once (${steps} distinct lengths)`);
  assert.ok(lengths.every((n,i)=>i===0||n>=lengths[i-1]),'it only grows');
  assert.equal(await page.locator('[aria-label="Draft answer"]').count(),0,'the checked answer replaced the draft');
  assert.deepEqual(errors,[]);
  console.log('streaming reveal browser: ok');
}finally{await browser?.close();server.close()}
