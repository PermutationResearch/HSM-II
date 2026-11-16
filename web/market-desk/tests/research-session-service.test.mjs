import {test} from 'node:test';
import assert from 'node:assert/strict';
import {EventEmitter} from 'node:events';
import {mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {createSessionService} from '../research/session-service.mjs';
import {createSessionJournal} from '../../research/memory/session-journal.mjs';
import {createEvidenceStore} from '../../research/core/evidence-store.mjs';
import {completionEnvelope,assertWriteback} from '../../research/memory/writeback.mjs';
const THREAD='9a456af7-319f-43fc-81dc-23b58adf199d',identity=()=>({model:'scripted',code:'fixed'});
class Response extends EventEmitter{constructor(){super();this.events=[];this.writableEnded=false;}writeHead(){}write(s){this.events.push(JSON.parse(s));}end(){this.writableEnded=true;this.emit('end');}}
async function until(fn){for(let i=0;i<200;i++){if(fn())return;await new Promise(r=>setTimeout(r,5));}throw Error('Timed out');}
function setup(t,run){const home=mkdtempSync(join(tmpdir(),'session-service-')),evidence=createEvidenceStore({home}),store=createSessionJournal({home,evidence}),service=createSessionService({store,identity,run});t.after(async()=>{await service.close();evidence.close();rmSync(home,{recursive:true,force:true});});return {store,service};}

test('closing a browser does not cancel an accepted session; reconnect and retry use its recorded events',async t=>{
 let calls=0,release;const wait=new Promise(r=>release=r);
 const {store,service}=setup(t,async(body,res,journal)=>{calls++;res.writeHead(200);await wait;res.write(JSON.stringify({type:'answer',text:'Saved'})+'\n');res.end(JSON.stringify({type:'done'})+'\n');});
 const body={thread_id:THREAD,message_id:'once',question:'Research'},client=new Response();
 const id=service.submit(body,client);await until(()=>calls===1);client.emit('close');release();await until(()=>store.get(id).status==='finished');
 const reopened=new Response();assert.equal(service.submit(body,reopened),id);assert.equal(calls,1);assert.equal(reopened.writableEnded,true);
 const receipt=assertWriteback(store.writeback(id));assert.equal(receipt.no_output_reason.code,'conversation_only');
 assert.deepEqual(reopened.events.filter(e=>e.type!=='session'),[{type:'answer',text:'Saved'},completionEnvelope(receipt)]);
});

test('a server-owned inbox runs without a browser, serializes each session, and ends cancelled work explicitly',async t=>{
 let running=0,peak=0,started=0;
 const {store,service}=setup(t,async(body,res)=>{running++;started++;peak=Math.max(peak,running);res.writeHead(200);await new Promise(resolve=>{const timer=setTimeout(resolve,30);res.once('close',()=>{clearTimeout(timer);resolve();});});running--;res.end(JSON.stringify({type:'done'})+'\n');});
 const a=service.submit({thread_id:THREAD,message_id:'a',question:'A'}),b=service.submit({thread_id:THREAD,message_id:'b',question:'B'});
 await until(()=>started===1);service.cancel(a,THREAD);await until(()=>store.get(b).status==='finished');assert.equal(peak,1);assert.equal(store.get(a).status,'cancelled');assert.equal(started,2);
});

test('a new service drains persisted inbox rows after restart without a browser',async t=>{
 const home=mkdtempSync(join(tmpdir(),'session-inbox-')),evidence=createEvidenceStore({home});let store=createSessionJournal({home,evidence});
 const row=store.enqueue({sessionId:THREAD,messageId:'pending',body:{thread_id:THREAD,question:'Saved request'},identity:identity()});store.close();store=createSessionJournal({home,evidence});
 let calls=0;const service=createSessionService({store,identity,run:async(body,res)=>{assert.equal(body.question,'Saved request');calls++;res.end(JSON.stringify({type:'done'})+'\n');}});
 try{service.start();await until(()=>store.get(row.id).status==='finished');assert.equal(calls,1);}finally{await service.close();evidence.close();rmSync(home,{recursive:true,force:true});}
});
