// Research cards in the chat: one element per card id, a reopened card re-reads its source, a dead card shows no
// figures, and a card drawn just now is not re-read. The server is a fixture; the client and registry are the real ones.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const id='0d1c6f3a-5b2e-4c7d-9a10-2b3c4d5e6f70',now=Math.floor(Date.now()/1000);
const grid=price=>({kind:'data_grid',title:'Macro list',source:'Hyperliquid',unit:'',compact:true,rows:[],grid:{columns:[{key:'name',label:'Instrument'},{key:'price',label:'Price'}],records:[{name:'Gold',price}]}});
const cardPayload=(version,extra={},visual=grid(4000))=>({kind:'research_card',card:{id,version,title:'Macro list',source:'macro_board',source_label:'Hyperliquid macro board',view:'data_grid',refresh:{policy:'on_open'},dashboard:version>1?'Macro':null,status:'live',observed_at:now-7200,age_seconds:60,rendered_at:now-7200,...extra},visual,book:null});
const saved=[{question:'Show the macro board as a card',events:[{type:'evidence',name:'create_card',data:cardPayload(1)},{type:'answer',text:'Saved.'}]},{question:'Put it in my Macro dashboard',events:[{type:'evidence',name:'update_card',data:cardPayload(2)},{type:'answer',text:'Moved.'}]}];
const dead={kind:'research_card',card:{id,version:2,title:'Macro list',source:'macro_board',source_label:'Hyperliquid macro board',view:'data_grid',refresh:{policy:'on_open'},dashboard:'Macro',status:'dead',error:'provider unreachable',last_good_at:now-7200,last_good_age_seconds:7200,rendered_at:now},visual:null,book:null};
let renders=0;
const server=createServer(async(req,res)=>{
  if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(chat)}
  if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
  if(req.url==='/mcp-app-host.js'){res.setHeader('content-type','text/javascript');return res.end('')}
  if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end(JSON.stringify({threads:[{id:'5f0c2b1e-8d3a-4b6c-9e7f-1a2b3c4d5e6f',title:'Saved cards fixture',turns:saved}],errors:[]}))}
  if(req.url==='/card-render'){let body='';for await(const chunk of req)body+=chunk;renders+=1;assert.equal(JSON.parse(body).card_id,id);res.setHeader('content-type','application/json');return res.end(JSON.stringify(dead))}
  if(req.url==='/ask'){for await(const _ of req){}res.writeHead(200,{'content-type':'application/x-ndjson'});return res.end([{type:'evidence',name:'create_card',data:cardPayload(3,{rendered_at:now,observed_at:now-30,age_seconds:30},grid(4100))},{type:'answer',text:'Saved a fresh card.'},{type:'done'}].map(item=>JSON.stringify(item)).join('\n')+'\n')}
  res.writeHead(200,{'content-type':'text/html'});res.end(html);
});
await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));let browser;
try{
  browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
  const page=await browser.newPage({viewport:{width:1280,height:900}});page.setDefaultTimeout(8000);await page.goto(`http://127.0.0.1:${server.address().port}/`);
  if(await page.getByRole('button',{name:'Show sidebar'}).isVisible())await page.getByRole('button',{name:'Show sidebar'}).click();
  await page.getByRole('button',{name:'Saved cards fixture'}).click();
  const card=page.locator('.research-card');
  await page.locator('.research-card[data-status=dead]').waitFor();
  assert.equal(await card.count(),1,'one element per card id');
  assert.match(await page.locator('.research-card-pointer').innerText(),/Macro list · updated below \(v2\)/,'the older appearance points to the newer one');
  assert.equal(renders,1,'only the current appearance re-reads its source');
  const text=await card.innerText();
  assert.match(text,/Source failed: provider unreachable/);
  assert.match(text,/Last good read 2 h old/);
  assert.match(text,/source failed\s+Hyperliquid macro board · refreshes on open · Macro dashboard · v2/);
  assert.ok(!/4,?000/.test(text),'a dead card shows no figures');
  await page.getByLabel('Research question').fill('Make a fresh card');await page.getByRole('button',{name:'Send'}).click();
  await page.getByText('Saved a fresh card.').waitFor();
  const fresh=page.locator('.research-card[data-status=live]');
  assert.match(await fresh.innerText(),/4,?100/);
  assert.match(await fresh.innerText(),/live\s+30 s old/);
  await page.waitForTimeout(300);
  assert.equal(renders,1,'a card drawn just now is not re-read');
  console.log('research cards: identity, reopen refresh, dead state and fresh cards passed');
}finally{await browser?.close();await new Promise(resolve=>server.close(resolve))}
