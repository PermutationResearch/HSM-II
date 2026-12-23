import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync,rmSync,existsSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {createEvidenceStore} from '../../research/core/evidence-store.mjs';
import {createSessionJournal} from '../../research/memory/session-journal.mjs';
import {repeatControls} from '../../research/learning/product-score.mjs';
import {readSessionCost,settleSessionCost,withSessionCost,sessionCostScorecards,sessionCostRanges,sessionCostControls} from '../research/product-session-cost.mjs';
const identity={model:'fixed',policy:'fixed'},call=(id,input,kind='step',ok=true,model='fixed')=>({call_id:id,input_tokens:input,output_tokens:2,cached_input_tokens:0,cache_write_input_tokens:0,provider:'fixture',model,kind,ok});
const grade={id:'report-fixture',product:'trenches',snapshot_id:'a'.repeat(64),pass:true,void:false,pinned:true,figures:[{ok:true}],unsupported:[],zooms:0,tokens:{input:10},code:{tree_sha256:'fixed',host:{tree_sha256:'fixed'},settings:{}},policy:{version:'fixed'},lifecycle:{state:'finished'}};

test('the reporting reader joins real parent/child journal rows and waits for unfinished children without a trace fallback',async()=>{
 const home=mkdtempSync(join(tmpdir(),'product-session-cost-')),evidence=createEvidenceStore({home}),store=createSessionJournal({home,evidence});
 try{
  const root=store.enqueue({sessionId:'thread',messageId:'root',body:{},identity}),parent=store.begin(root.id,identity);await parent.call('model:step',{},()=>({records:[call('parent',10)]}));
  const child=store.enqueue({sessionId:'thread:task',messageId:'child',body:{},identity,parentId:root.id,taskId:'task'});parent.finish('finished');
  let usage=readSessionCost({home,threadId:'thread',turnId:root.id});assert.equal(usage.available,true);assert.equal(usage.settled,false);assert.equal(usage.totals.input_tokens,null);assert.equal(usage.known_subtotals.input_tokens,10);
  const worker=store.begin(child.id,identity);await worker.call('model:step',{},()=>({records:[call('child-failed-attempt',20,'step',false)]}));await worker.call('model:repair',{},()=>({records:[call('child-repair',30,'repair')]}));worker.finish('finished');
  usage=readSessionCost({home,threadId:'thread'});assert.equal(usage.settled,true);assert.equal(usage.totals.input_tokens,60);assert.equal(usage.calls.length,3);
  const result=withSessionCost(grade,usage);assert.equal(result.tokens.input,60);assert.equal(result.tokens.repair_input,30);assert.equal(result.tokens.repair_calls,1);assert.deepEqual(result.trace_tokens,{input:10});
  for(const key of ['pass','void','pinned','figures','unsupported'])assert.deepEqual(result[key],grade[key],'cost reporting cannot change '+key);
  assert.equal(readSessionCost({home,threadId:'different',turnId:root.id}).available,false);
  const absent=join(home,'absent');assert.equal(readSessionCost({home:absent,threadId:'none'}).available,false);assert.equal(existsSync(join(absent,'sessions.sqlite')),false);
 }finally{store.close();evidence.close();rmSync(home,{recursive:true,force:true});}
});

test('tokens per correct answer include failed and void attempts, and missing costs invalidate the total',()=>{
 const usage=input=>({available:true,settled:true,calls:[call('call-'+input,input)],totals:{input_tokens:input,output_tokens:2,cached_input_tokens:0,cache_write_input_tokens:0},known_subtotals:{input_tokens:input},pending_turn_ids:[]});
 const results=[withSessionCost(grade,usage(60)),withSessionCost({...grade,pass:false},usage(20)),withSessionCost({...grade,pass:false,void:true},usage(15))];
 let card=sessionCostScorecards(results).trenches;assert.equal(card.correct,1);assert.equal(card.void,1);assert.equal(card.input_tokens,95);assert.equal(card.input_per_correct,95);assert.equal(card.cost_attempts,3);
 const unknown=withSessionCost({...grade,pass:false},{...usage(30),settled:false,pending_turn_ids:['child'],totals:{input_tokens:null,output_tokens:null,cached_input_tokens:null,cache_write_input_tokens:null}});
 card=sessionCostScorecards([...results,unknown]).trenches;assert.equal(card.input_tokens,null);assert.equal(card.input_per_correct,null);assert.equal(card.known_input_tokens,125);assert.equal(card.unknown_cost_runs,1);
 assert.equal(sessionCostControls([[...results,unknown]]).consistent,false);assert.equal(sessionCostControls([results]).consistent,true);
 assert.equal(sessionCostRanges([results,[unknown]]).trenches.input_per_correct,null,'a known repeat cannot hide a repeat with missing costs');
 const missing=withSessionCost(grade,{available:false,reason:'No durable journal'});assert.equal(missing.tokens,null);assert.deepEqual(missing.trace_tokens,grade.tokens);
});

test('worker step models join the observed model controls without changing correctness',()=>{
 const usage={available:true,settled:true,calls:[call('parent',10),call('child',20,'step',true,'changed-child-model')],totals:{input_tokens:30},known_subtotals:{input_tokens:30}};
 const result=withSessionCost(grade,usage);assert.equal(result.pass,true);assert.equal(result.step_models.length,2);assert.ok(repeatControls([[result]]).reasons.includes('main model or provider changed'));
 const unreported=withSessionCost(grade,{...usage,calls:[{...call('missing-model',10),model:null}]});assert.equal(unreported.model_metadata_missing,true);
});

test('settlement is bounded and never presents unfinished costs as a completed total',async()=>{
 let clock=0,reads=0;const pending={available:true,settled:false,pending_turn_ids:['child']},finished={available:true,settled:true};
 const read=()=>++reads<3?pending:finished,sleep=async ms=>{clock+=ms};
 assert.equal(await settleSessionCost({}, {ms:1000,read,sleep,now:()=>clock}),finished);assert.equal(reads,3);
 clock=0;const timed=await settleSessionCost({}, {ms:300,read:()=>pending,sleep,now:()=>clock});assert.equal(timed,pending);assert.equal(clock,300);
 await assert.rejects(settleSessionCost({}, {ms:-1}),/nonnegative/);
});

test('legacy inferred roles preserve input totals but cannot certify a repair count',()=>{
 const usage={available:true,settled:true,calls:[{...call('legacy',19),kind_inferred:true}],totals:{input_tokens:19,cached_input_tokens:0,cache_write_input_tokens:0,output_tokens:2},known_subtotals:{input_tokens:19}};
 const result=withSessionCost(grade,usage);assert.equal(result.tokens.input,19);assert.equal(result.tokens.repair_calls,null);assert.equal(result.tokens.repair_input,null);assert.equal(result.tokens.calls,null);
});
