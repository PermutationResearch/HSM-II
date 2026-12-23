// Real browser + real SQLite inbox service; deterministic research work, with no model or external source calls.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFileSync,mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';
import {createChatMemory} from '../research/chat-memory.mjs';
import {createSessionService} from '../research/session-service.mjs';
import {createSessionJournal} from '../../research/memory/session-journal.mjs';
import {createEvidenceStore} from '../../research/core/evidence-store.mjs';
const html=readFileSync(new URL('../../research/ui/local-workspace.html',import.meta.url)),js=readFileSync(new URL('../../research/ui/chat-workspace.js',import.meta.url));
const home=mkdtempSync(join(tmpdir(),'reconnect-browser-')),evidence=createEvidenceStore({home}),store=createSessionJournal({home,evidence}),gates=new Map(),requests=[],attachments=[],responses=new Map(),counts=new Map();
const memory=createChatMemory({home,evidence,sessionState:(id,thread)=>store.state(id,thread),modelCall:async()=>({content:'Fixture summary'})});
const service=createSessionService({store,identity:()=>({model:'fixed-script',policy:'fixed'}),run:async(body,res,journal)=>{
 const question=body.question;counts.set(question,(counts.get(question)||0)+1);const chat=journal.memory(memory.open(body.thread_id));chat.append([{kind:'user',text:question}]);res.writeHead(200);
 res.write(JSON.stringify({type:'step',text:'Retained observation for '+question})+'\n');
 let cancelled=false;res.once('close',()=>{cancelled=true;gates.get(question)?.()});
 await journal.call('source',{question},()=>new Promise(resolve=>gates.set(question,resolve)),{tool:true});
 if(!cancelled){const text='Saved answer for '+question;chat.append([{kind:'talk',text}]);res.write(JSON.stringify({type:'answer',text})+'\n')}
 res.end(JSON.stringify({type:'done'})+'\n');
}});
let lostHeader=false,lostHeadersFor=null,offlineAttach=false;
const server=createServer(async(req,res)=>{try{
 if(req.url==='/chat.js')return res.writeHead(200,{'content-type':'text/javascript'}).end(js);
 if(req.url==='/threads')return res.writeHead(200,{'content-type':'application/json'}).end(JSON.stringify(memory.list()));
 if(req.url==='/ask'||req.url==='/session-stream'||req.url==='/session-cancel'){
  let raw='';for await(const b of req)raw+=b;const body=JSON.parse(raw);
  if(req.url==='/ask'){requests.push({raw,body});responses.set(body.question,res);if(lostHeader||body.question===lostHeadersFor){lostHeader=false;service.submit(body);res.destroy();return}service.submit(body,res);return}
  if(req.url==='/session-stream'){attachments.push(body);if(offlineAttach)return res.writeHead(503).end('{}');service.attach(body.turn_id,body.thread_id,res,body.after??0);return}
  const id=body.turn_id??store.forMessage(body.thread_id,body.message_id)?.id;return res.writeHead(200,{'content-type':'application/json'}).end(JSON.stringify(service.cancel(id,body.thread_id)));
 }
 if(req.url==='/')return res.writeHead(200,{'content-type':'text/html','Content-Security-Policy':"default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self'; img-src 'self' data:; base-uri 'none'"}).end(html);
 if(req.url.endsWith('.js'))return res.writeHead(200,{'content-type':'text/javascript'}).end('');
 res.writeHead(200,{'content-type':'application/json'}).end('{}');
}catch(error){res.writeHead(400,{'content-type':'application/json'}).end(JSON.stringify({error:error.message}))}});
await new Promise(r=>server.listen(0,'127.0.0.1',r));const url=`http://127.0.0.1:${server.address().port}/`;let browser;
async function until(fn){for(let i=0;i<400;i++){if(await fn())return;await new Promise(r=>setTimeout(r,10))}throw Error('Fixture condition timed out')}
async function openPage(){const context=await browser.newContext(),page=await context.newPage();await page.goto(url);return {context,page}}
async function ask(page,question){await page.getByLabel('Research question').fill(question);await page.getByRole('button',{name:'Send',exact:true}).click();await page.getByText('Retained observation for '+question,{exact:true}).waitFor()}
async function finish(page,question){gates.get(question)({source:'fixture'});await page.getByText('Saved answer for '+question,{exact:true}).waitFor();await page.waitForFunction(()=>!document.querySelector('#send').hidden);assert.equal(await page.getByText('Saved answer for '+question,{exact:true}).count(),1);assert.equal(counts.get(question),1);const turns=await page.evaluate(()=>JSON.parse(localStorage.getItem('research-chat-v1')).flatMap(c=>c.turns));const turn=turns.find(t=>t.question===question);assert.equal(turn.session.status,'finished');assert.match(turn.completion.writeback_id,/^wb_[0-9a-f]{64}$/)}
try{
 browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
 {
  const {context,page}=await openPage(),question='reconnect after observation';await ask(page,question);responses.get(question).destroy();await until(()=>attachments.some(a=>a.turn_id===store.latest(requests[0].body.thread_id).id&&a.after>0));await finish(page,question);assert.equal(await page.getByText('Retained observation for '+question,{exact:true}).count(),1);assert.equal(requests.filter(r=>r.body.question===question).length,1);await context.close();
 }
 {
  const {context,page}=await openPage(),question='lost initial header';lostHeader=true;await ask(page,question);await finish(page,question);const attempts=requests.filter(r=>r.body.question===question);assert.equal(attempts.length,2);assert.equal(attempts[0].raw,attempts[1].raw,'an unknown acceptance retries the original bytes and message key');await context.close();
 }
 {
  let {context,page}=await openPage();const question='reopen pending conversation';await ask(page,question);const thread=requests.find(r=>r.body.question===question).body.thread_id;await context.close();
  ({context,page}=await openPage());await page.locator('#threads .thread').filter({hasText:question}).click();await page.getByText('Retained observation for '+question,{exact:true}).waitFor();await finish(page,question);assert.equal(requests.filter(r=>r.body.question===question).length,1,'reopening attaches; it never submits the question again');assert.equal(store.latest(thread).status,'finished');await context.close();
 }
 {
  const {context,page}=await openPage(),question='cancel during reconnect';await ask(page,question);offlineAttach=true;responses.get(question).destroy();await page.getByText('Connection lost. Reconnecting…',{exact:true}).waitFor();await page.locator('#stop-research').click();await until(()=>store.latest(requests.find(r=>r.body.question===question).body.thread_id).status==='cancelled');assert.equal(counts.get(question),1);offlineAttach=false;await context.close();
 }
 {
  const {context,page}=await openPage(),question='cancel before acceptance header';lostHeadersFor=question;await page.getByLabel('Research question').fill(question);await page.getByRole('button',{name:'Send',exact:true}).click();await until(()=>counts.get(question)===1);await page.getByText('Connection lost. Reconnecting…',{exact:true}).waitFor();await page.locator('#stop-research').click();await until(()=>store.latest(requests.find(r=>r.body.question===question).body.thread_id).status==='cancelled');assert.equal(counts.get(question),1);lostHeadersFor=null;await context.close();
 }
 console.log('Research reconnect browser: cursor replay, lost headers, clean-browser reopening and cancellation passed');
}finally{for(const release of gates.values())release({});await browser?.close();await service.close();memory.close();evidence.close();await new Promise(r=>server.close(r));rmSync(home,{recursive:true,force:true})}
