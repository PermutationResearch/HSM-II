// The model's own reads stay out of the chat (2026-11-09, found running user-style chats): paging an earlier result
// (zoom_evidence) and a renderer lookup (ui_catalog) draw no card and leave no skeleton, live or reopened, while the
// real cards and the answer still show; a question about the renderer catalog still gets its catalog card. Chats are
// listed newest first. Fixture server; real client.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const zoom={kind:'evidence_zoom',tool:'get_hyperliquid_candles',path:'rows',type:'array',offset:0,count:3,next_offset:null,items:[{time:1793606400,open:78079,high:78388,low:78047,close:78212}]};
const catalog={kind:'renderer_catalog',schema:'research-renderer-catalog/v1',entry:{kind:'time_series',family:'visual',purpose:'A line of one value over time.',renderer:'researchChart',fields:{required:['rows[].value'],optional:[]},tokens:['--vt-fg'],example:{kind:'time_series',rows:[{label:'a',value:1}]}},fields_note:'',token_roles:''};
const card={kind:'macro_board',source:'Hyperliquid',quotes:[{label:'BTC',symbol:'BTC',price:73760.5,change_pct:-2.8}]};
const dataCatalog={schema:'research-data-catalog/v1',sources:[{id:'coinmetrics',title:'Coin Metrics Community',kind:'live_api',status:'implemented',tools:['list_free_crypto_metrics'],metrics:[{id:'coinmetrics:CapMVRVCur',unit:'ratio'}]}]};
const turn=question=>[{type:'step',text:'Reading the data catalog',tool:'list_data_catalog',id:'d1'},{type:'evidence',name:'list_data_catalog',data:dataCatalog},{type:'step',text:'Reading the macro board',tool:'get_macro_board',id:'m1'},{type:'evidence',name:'get_macro_board',data:card},{type:'step',text:'Reading part of an earlier result',tool:'zoom_evidence',id:'z1'},{type:'evidence',name:'zoom_evidence',data:zoom},{type:'step',text:'Using ui catalog',tool:'ui_catalog',id:'u1'},{type:'evidence',name:'ui_catalog',data:catalog},{type:'evidence',name:'run_code',args:{code:"const rows=await tool('get_series',{asset:'BTC'}); const last=rows.rows.at(-1); return {close:last.close,count:rows.rows.length};"},data:{kind:'code_run',ok:true,elapsed_ms:640,result:JSON.stringify({close:73760.5,count:91}),receipts:[{n:1,tool:'get_series',args:{asset:'BTC'},ok:true,bytes:9000,digest:'price_series · rows: 91',ms:160,evidence_id:'ev_1'}],logs:[],note:'Sandboxed.'}},{type:'answer',text:`Answer to: ${question}`},{type:'done'}];
const saved=[{id:'0c0e51f9-d566-4b3a-baac-b14896529e07',title:'Older chat',updated_at:1794000000,turns:[{question:'Older chat',events:turn('Older chat').filter(e=>e.type!=='done')}]},{id:'c407a306-cb3d-4726-bc7c-6572bb8b37cf',title:'Newest chat',updated_at:1794200000,turns:[{question:'Newest chat',events:turn('Newest chat').filter(e=>e.type!=='done')}]}];
const server=createServer(async(req,res)=>{
  if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(chat)}
  if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
  if(req.url==='/mcp-app-host.js'){res.setHeader('content-type','text/javascript');return res.end('')}
  if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end(JSON.stringify({threads:saved,errors:[]}))}
  if(req.url==='/ask'){let b='';for await(const c of req)b+=c;const {question}=JSON.parse(b);res.writeHead(200,{'content-type':'application/x-ndjson'});for(const e of turn(question)){res.write(JSON.stringify(e)+'\n');await new Promise(r=>setTimeout(r,30))}return res.end()}
  res.writeHead(200,{'content-type':'text/html'});res.end(html);
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));let browser;
try{
  browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
  const page=await browser.newPage({viewport:{width:1100,height:900}});page.setDefaultTimeout(6000);
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  await page.locator('#threads .thread',{hasText:'Older chat'}).waitFor();
  assert.deepEqual(await page.locator('#threads .thread').allInnerTexts(),['Newest chat','Older chat'],'saved chats are listed newest first');
  const cards=()=>page.locator('#messages .timeline').last().evaluate(t=>[...t.querySelectorAll(':scope > *')].map(n=>n.querySelector('h3')?.textContent||n.className.split(' ')[0]));
  // Live.
  await page.getByLabel('Research question').fill('What is BTC doing today?');await page.getByLabel('Research question').press('Enter');
  await page.getByText('Answer to: What is BTC doing today?').waitFor();await page.waitForTimeout(300);
  const live=await cards();
  assert.ok(live.some(t=>/macro board/i.test(t)),`a real card still shows (got ${live.join(', ')})`);
  assert.ok(!live.some(t=>/·\s*rows|Renderer ·/.test(t)),`no card for the model's own reads (got ${live.join(', ')})`);
  assert.ok(!live.includes('Data catalog'),`the data catalog draws no card unless the question asks what data exists (got ${live.join(', ')})`);
  assert.equal(await page.locator('#messages .skeleton-slot').count(),0,'no skeleton waits for a card that never comes');
  assert.equal(await page.evaluate(()=>[...document.querySelectorAll('#messages pre')].filter(p=>!p.closest('.code-run')).length),0,'no raw JSON is drawn in the chat');
  assert.equal(await page.locator('#threads .thread').first().innerText(),'What is BTC doing today?','the chat just used moves to the top');
  // A code run reads like Cursor's: one collapsed line, then the code as numbered statements, the calls and the output.
  const run=page.locator('#messages .code-run').last();assert.equal(await run.locator('.code-run-meta').innerText(),'1 tool call · 0.6 s · 3 lines','the run is one line: calls, time and code length');
  assert.equal(await run.evaluate(e=>e.open),false,'a finished run starts collapsed');await run.locator('summary').first().click();
  assert.deepEqual(await run.locator('.code-block code').allInnerTexts(),["const rows=await tool('get_series',{asset:'BTC'});",'const last=rows.rows.at(-1);','return {close:last.close,count:rows.rows.length};'],'the code shows one statement per line');
  assert.ok(await run.locator('.code-block .tok-keyword').count()>=3,'keywords are tinted');assert.equal(await run.locator('.code-run-output dd').allInnerTexts().then(v=>v.join(' | ')),'73,760.5 | 91','the output reads as rows');
  // A generic card's Details read on a light surface.
  await page.getByRole('button',{name:'Switch to light theme'}).click();await page.waitForTimeout(500);const generic=page.locator('#messages .generic-details').last();await generic.evaluate(box=>{box.open=true;for(const d of box.querySelectorAll('details'))d.open=true});
  const worst=await generic.evaluate(box=>{const lum=c=>{const [r,g,b]=c.match(/\d+(\.\d+)?/g).slice(0,3).map(Number).map(v=>{v/=255;return v<=.03928?v/12.92:((v+.055)/1.055)**2.4});return .2126*r+.7152*g+.0722*b};const surface=e=>{for(let n=e;n;n=n.parentElement){const c=getComputedStyle(n).backgroundColor;if(!/rgba\(.*,\s*0\)$|transparent/.test(c))return c}return 'rgb(255,255,255)'};return [...box.querySelectorAll('.data-value,.data-label')].map(e=>{const bg=lum(surface(e)),l=lum(getComputedStyle(e).color);return {ratio:(Math.max(l,bg)+.05)/(Math.min(l,bg)+.05),cls:e.className,color:getComputedStyle(e).color,text:e.textContent.slice(0,20)}}).sort((a,b)=>a.ratio-b.ratio)[0]});
  assert.ok(worst.ratio>=4.5,`light-mode details read at 4.5:1 or better (worst ${worst.ratio.toFixed(2)}: ${worst.cls} ${worst.color} "${worst.text}")`);
  await page.getByRole('button',{name:'Switch to dark theme'}).click();
  // Reopened.
  await page.locator('#threads .thread',{hasText:'Older chat'}).click();await page.getByText('Answer to: Older chat').waitFor();
  assert.ok(!(await cards()).some(t=>/·\s*rows|Renderer ·/.test(t)),'a reopened chat hides them too');
  // A catalog question keeps the catalog card.
  await page.locator('#new-chat').click();await page.getByLabel('Research question').fill('Look up the renderer catalog: which kind draws a time series?');await page.getByLabel('Research question').press('Enter');
  await page.getByText('Answer to: Look up the renderer catalog').waitFor();await page.waitForTimeout(300);
  assert.ok((await cards()).includes('Renderer · time_series'),'a question about the catalog still shows the catalog card');
  await page.locator('#new-chat').click();await page.getByLabel('Research question').fill('What data sources do you have access to?');await page.getByLabel('Research question').press('Enter');
  await page.getByText('Answer to: What data sources do you have access to?').waitFor();await page.waitForTimeout(300);
  assert.ok((await cards()).includes('Data catalog'),'a question about available data shows the data catalog card');
}finally{await browser?.close();server.close()}
