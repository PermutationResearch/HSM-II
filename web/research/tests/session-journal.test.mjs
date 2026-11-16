import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync,rmSync,statSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {createSessionJournal,ReplayStopped} from '../memory/session-journal.mjs';
import {createEvidenceStore} from '../core/evidence-store.mjs';
import {Memory} from '../memory/memory.mjs';
import {runAgentTurn} from '../core/local-research-agent.mjs';
import {journalModelCall} from '../memory/journal-model.mjs';

function fixture(t){const home=mkdtempSync(join(tmpdir(),'research-sessions-'));t.after(()=>rmSync(home,{recursive:true,force:true}));const evidence=createEvidenceStore({home});t.after(()=>evidence.close());return {home,evidence};}
const identity={model:'scripted',runtime:'fixed',policy:{version:1}};
const message={sessionId:'session',messageId:'message',body:{question:'Research'},identity};

test('one inbox message has one turn; completed calls and keyed chat writes replay once',async t=>{
  const f=fixture(t),store=createSessionJournal(f);t.after(()=>store.close());
  const row=store.enqueue(message);assert.equal(store.enqueue(message).id,row.id);
  assert.throws(()=>store.enqueue({...message,body:{question:'Different'}}),/different body/);
  let calls=0;const memory=Memory.open(join(f.home,'chat.sqlite'));t.after(()=>memory.close());
  let journal=store.begin(row.id,identity);
  const first=await journal.call('model',{question:'Research'},()=>{calls++;return {content:'Hello',usage:{input_tokens:10}};});
  journal.memory(memory).append([{kind:'user',text:'Research'},{kind:'talk',text:first.content}]);
  journal=store.begin(row.id,identity);
  assert.deepEqual(await journal.call('model',{question:'Research'},()=>{throw Error('Must not call provider');}),first);
  journal.memory(memory).append([{kind:'user',text:'Research'},{kind:'talk',text:first.content}]);
  assert.equal(calls,1);assert.equal(memory.log.length,2);
  journal.finish('finished');journal.finish('failed','late error');assert.equal(store.get(row.id).status,'finished');
  assert.equal(statSync(join(f.home,'sessions.sqlite')).mode&0o777,0o600);
});

test('uncompleted intent and request divergence stop before outside I/O',async t=>{
  const f=fixture(t);let store=createSessionJournal({...f,onWrite:(kind)=>{if(kind==='intent')throw Error('simulated power cut');}});
  const row=store.enqueue(message),journal=store.begin(row.id,identity);let calls=0;
  await assert.rejects(journal.call('source',{symbol:'ETH'},()=>{calls++;}),/power cut/);store.close();
  store=createSessionJournal(f);t.after(()=>store.close());
  const resumed=store.begin(row.id,identity);
  await assert.rejects(resumed.call('source',{symbol:'ETH'},()=>{calls++;}),e=>e instanceof ReplayStopped&&e.status==='unknown');assert.equal(calls,0);
  await assert.rejects(store.begin(row.id,identity).call('source',{symbol:'BTC'},()=>{calls++;}),/diverged/);assert.equal(calls,0);
});

test('changed runtime or policy blocks a wake and consumes its inbox with an explicit final status',t=>{
  const f=fixture(t),store=createSessionJournal(f);t.after(()=>store.close());const row=store.enqueue(message);
  assert.throws(()=>store.begin(row.id,{...identity,runtime:'other'}),/blocked/);
  assert.equal(store.get(row.id).status,'blocked');assert.equal(store.pending().length,0);
});

test('child ownership is stable and a child cannot create another child session',t=>{
  const f=fixture(t),store=createSessionJournal(f);t.after(()=>store.close());const root=store.enqueue(message),other=store.enqueue({...message,messageId:'other'});
  const child={sessionId:'session:task_a',messageId:'child',body:{brief:'Read retained data'},identity,parentId:root.id,taskId:'task_a'};
  const row=store.enqueue(child);assert.equal(row.parent_turn_id,root.id);
  assert.throws(()=>store.enqueue({...child,parentId:other.id}),/another parent/);
  assert.throws(()=>store.enqueue({...child,sessionId:'grandchild',parentId:row.id,taskId:'task_b'}),/one level/);
});

test('skipping a replayed outer checkpoint cannot reuse its nested model-call counter',async t=>{
  const f=fixture(t),store=createSessionJournal(f);t.after(()=>store.close());const row=store.enqueue(message);let calls=0;
  let journal=store.begin(row.id,identity);
  const context=()=>journal.call('context',{},()=>journal.call('model:recall',{candidate:'A'},()=>{calls++;return 'admitted A';}));
  assert.equal(await context(),'admitted A');
  journal=store.begin(row.id,identity);assert.equal(await context(),'admitted A');
  const next=()=>journal.call('read',{},()=>journal.call('model:recall',{candidate:'B'},()=>{calls++;return 'admitted B';}));
  assert.equal(await next(),'admitted B');assert.equal(calls,2);
  journal=store.begin(row.id,identity);assert.equal(await context(),'admitted A');assert.equal(await next(),'admitted B');assert.equal(calls,2);
});

test('parallel results replay in recorded completion order, by evidence handle',async t=>{
  const f=fixture(t),store=createSessionJournal(f);t.after(()=>store.close());const row=store.enqueue(message);
  const run=async item=>{await new Promise(r=>setTimeout(r,item===1?20:1));return {item,value:item*5};};
  const first=[];for await(const r of store.begin(row.id,identity).batch([1,2],run))first.push(r);
  const replay=[];for await(const r of store.begin(row.id,identity).batch([1,2],()=>{throw Error('Repeated I/O');}))replay.push(r);
  assert.deepEqual(first.map(r=>r.item),[2,1]);assert.deepEqual(replay,first);assert.equal(store.references().length,2);
});

test('failed provider calls retain their usage and replay their stream without another request',async t=>{
  const f=fixture(t),store=createSessionJournal(f);t.after(()=>store.close());const row=store.enqueue(message);let calls=0;
  async function attempt(journal){const records=[],deltas=[];const call=journalModelCall(async(input,options)=>{calls++;options.onUsage({input_tokens:80,output_tokens:4});options.onDelta('Partial draft');throw Object.assign(Error('Interrupted draft'),{code:'FIXTURE_ABORT'});},{journal,record:r=>records.push(r),provider:()=> 'scripted'});
    await assert.rejects(call({messages:[],tools:[]},{onDelta:d=>deltas.push(d)}),e=>e.code==='FIXTURE_ABORT');return {records,deltas};}
  const first=await attempt(store.begin(row.id,identity)),replay=await attempt(store.begin(row.id,identity));
  assert.equal(calls,1);assert.deepEqual(replay,first);assert.equal(first.records[0].input_tokens,80);assert.equal(first.records[0].ok,false);
});

test('missing evidence blocks replay without replacing the source observation',async t=>{
  const f=fixture(t),store=createSessionJournal(f);t.after(()=>store.close());const row=store.enqueue(message);
  await store.begin(row.id,identity).call('source',{},()=>({value:12}),{tool:true});store.close();
  const broken=createSessionJournal({home:f.home,evidence:{get(){throw Error('missing');}}});
  await assert.rejects(broken.begin(row.id,identity).call('source',{},()=>{throw Error('repeated');},{tool:true}),/unavailable/);broken.close();
  // Prevent the test cleanup from closing this connection twice.
  store.close=()=>{};
});

test('the real controller resumes with identical provider inputs and no repeated source reads',async t=>{
  const f=fixture(t),store=createSessionJournal(f);t.after(()=>store.close());const row=store.enqueue(message);let reads=0,models=0;
  const inputs=[];
  const provider=async input=>{inputs.push(JSON.stringify(input));models++;return models===1?{content:'',tool_calls:[{id:'quote',type:'function',function:{name:'get_backpack_depth',arguments:{symbol:'ETH_USDC'}}}]}:{content:'The retained book is available.'};};
  const tools=[{name:'get_backpack_depth',description:'Read book',inputSchema:{type:'object',properties:{symbol:{type:'string'}}},handler:()=>{reads++;return {kind:'backpack_book',symbol:'ETH_USDC',bids:[[100,2]],asks:[[101,3]],observed_at:123};}}];
  async function turn(journal){return runAgentTurn({journal,question:'Show the ETH book',tools,toolMap:false,repair:false,evidenceStore:f.evidence,emit:()=>{},modelCall:input=>journal.call('model',input,()=>provider(input))});}
  assert.equal(await turn(store.begin(row.id,identity)),'The retained book is available.');
  assert.equal(await turn(store.begin(row.id,identity)),'The retained book is available.');
  assert.equal(reads,1);assert.equal(models,2);assert.equal(inputs.length,2);
});
