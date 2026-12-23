import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {createSessionJournal} from '../memory/session-journal.mjs';
import {journalModelCall} from '../memory/journal-model.mjs';
import {createTurnBudget,BUDGET_NOTE} from '../latency/turn-budget.mjs';
import {createEvidenceStore} from '../core/evidence-store.mjs';
import {runAgentTurn} from '../core/local-research-agent.mjs';

test('a crash after a slow retained read preserves the gathering budget and excludes downtime',async()=>{
 const home=mkdtempSync(join(tmpdir(),'session-budget-')),evidence=createEvidenceStore({home});
 let time=0,reads=0,models=0,crash=true,store;
 const identity={model:'scripted',runtime:'fixed'},records=[],inputs=[];
 const provider=async input=>{
  inputs.push(JSON.stringify(input));models++;
  if(models===1){time+=40;return {content:'',tool_calls:[{id:'book',function:{name:'get_backpack_depth',arguments:{symbol:'ETH_USDC'}}}]};}
  assert.ok(!input.tools.some(t=>t.function.name==='get_backpack_depth'));assert.ok(input.messages.some(m=>m.content===BUDGET_NOTE));time+=5;
  return {content:'The retained book is available.'};
 };
 const tools=[{name:'get_backpack_depth',description:'Read book',inputSchema:{type:'object',properties:{symbol:{type:'string'}}},handler:()=>{reads++;time+=50;return {kind:'backpack_book',symbol:'ETH_USDC',bids:[[100,2]],asks:[[101,3]]};}}];
 async function run(journal){
  const budget=createTurnBudget({ms:60,now:journal.clock,checkpoint:(kind,make)=>journal.value(journal.nextKey('budget:'+kind),make)});
  budget.start();
  const answer=await runAgentTurn({journal,question:'Read the ETH book',tools,toolMap:false,evidenceStore:evidence,emit:e=>{if(e.type==='tool_progress'&&e.status==='completed')budget.gathered();},modelCall:budget.wrap(journalModelCall(provider,{journal,provider:()=> 'scripted',record:r=>records.push(r)}))});
  assert.equal(budget.spent(),true);return answer;
 }
 try{
  store=createSessionJournal({home,evidence,monotonic:()=>time,onWrite:(kind,key)=>{if(crash&&kind==='result'&&key.startsWith('batch:')){crash=false;throw Error('simulated crash after retained read');}}});
  const row=store.enqueue({sessionId:'session',messageId:'once',body:{question:'Read the ETH book'},identity});
  await assert.rejects(run(store.begin(row.id,identity)),/simulated crash/);assert.equal(reads,1);assert.equal(models,1);
  store.close();time=1_000_000;
  store=createSessionJournal({home,evidence,monotonic:()=>time});
  assert.equal(await run(store.begin(row.id,identity)),'The retained book is available.');
  assert.equal(reads,1);assert.equal(models,2);assert.equal(records.at(-1).budget_spent_ms,90);
  const physicalInputs=[...inputs];time=2_000_000;
  assert.equal(await run(store.begin(row.id,identity)),'The retained book is available.');
  assert.deepEqual(inputs,physicalInputs);assert.equal(reads,1);assert.equal(models,2);
 }finally{store?.close();evidence.close();rmSync(home,{recursive:true,force:true});}
});
