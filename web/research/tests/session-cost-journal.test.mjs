import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync,rmSync} from 'node:fs';
import {join} from 'node:path';
import {tmpdir} from 'node:os';
import {createSessionJournal} from '../memory/session-journal.mjs';
import {journalModelCall} from '../memory/journal-model.mjs';
import {sessionUsage} from '../memory/session-usage.mjs';
import {createEvidenceStore} from '../core/evidence-store.mjs';

function fixture(t){
 const home=mkdtempSync(join(tmpdir(),'session-cost-journal-'));
 const evidence=createEvidenceStore({home}),store=createSessionJournal({home,evidence});t.after(()=>{store.close();evidence.close();rmSync(home,{recursive:true,force:true})});
 const identity={model:'scripted'},turn=store.enqueue({sessionId:'cost',messageId:'one',body:{question:'Research'},identity});
 return {store,turn,journal:store.begin(turn.id,identity)};
}
const input={messages:[{role:'user',content:'Research'}]};
const tokens={provider:'scripted',model:'fixed-model',input_tokens:19,cached_input_tokens:3,cache_write_input_tokens:0,output_tokens:2};

test('ordinary host model calls retain the step role needed for product model and cost controls',async t=>{
 const {store,turn,journal}=fixture(t);
 const call=journalModelCall(async(_,options)=>{options.onUsage(tokens);return {content:'Answer'}},{journal,record:()=>{},provider:()=> 'scripted'});
 await call(input);journal.finish('finished');
 const usage=sessionUsage(store.usageRows(turn.id));
 assert.equal(journal.modelRecords()[0].kind,'step');
 assert.equal(usage.calls.length,1);assert.equal(usage.calls[0].kind,'step');
 assert.equal(usage.calls[0].model,'fixed-model');assert.equal(usage.totals.input_tokens,19);
});

test('a final answer does not settle usage while its recorded reflection is still in flight',async t=>{
 const {store,turn,journal}=fixture(t);let release;
 const pending=new Promise(resolve=>{release=resolve});
 const call=journalModelCall(async(_,options)=>{await pending;options.onUsage(tokens);return {content:'Reflection'}},{journal,record:()=>{},provider:()=> 'scripted'});
 const reflection=call(input,{kind:'reflection'});journal.finish('finished');
 const before=sessionUsage(store.usageRows(turn.id));
 assert.equal(before.settled,false);assert.deepEqual(before.pending_turn_ids,[turn.id]);assert.equal(before.totals.input_tokens,null);
 release();await reflection;
 const after=sessionUsage(store.usageRows(turn.id));
 assert.equal(after.settled,true);assert.deepEqual(after.pending_turn_ids,[]);assert.equal(after.totals.input_tokens,19);assert.equal(after.calls[0].kind,'reflection');
});

test('legacy call roles come only from the retained model intent without rewriting history',()=>{
 const row={turn_id:'old',key:'model:step:0',kind:'model:step',status:'done',value:JSON.stringify({records:[{...tokens,kind:null}]})};
 const usage=sessionUsage({turns:[{id:'old',status:'finished'}],steps:[row]});
 assert.equal(usage.calls[0].kind,'step');assert.equal(usage.calls[0].kind_inferred,true);assert.equal(JSON.parse(row.value).records[0].kind,null);
 assert.equal(usage.totals.input_tokens,19);
});

test('the real research loop records repair calls separately from ordinary steps',async t=>{
 const {store,turn,journal}=fixture(t);const {runAgentTurn}=await import('../core/local-research-agent.mjs');let n=0;
 const call=journalModelCall(async(_,options)=>{options.onUsage(tokens);n++;return n===1?{tool_calls:[{function:{name:'get_backpack_depth',arguments:{}}}]}:n===2?{content:'The price is $1234.'}:{content:'The retained book is available.'}},{journal,record:()=>{},provider:()=> 'scripted'});
 await runAgentTurn({journal,question:'Read the book',toolMap:false,emit:()=>{},tools:[{name:'get_backpack_depth',description:'Read book',inputSchema:{type:'object',properties:{}},handler:()=>({kind:'backpack_book',best_bid:100,best_ask:101})}],modelCall:call});
 journal.finish('finished');assert.deepEqual(sessionUsage(store.usageRows(turn.id)).calls.map(c=>c.kind),['step','step','repair']);
});
