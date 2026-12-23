import test from 'node:test';
import assert from 'node:assert/strict';
import {createInteractiveWorkbench} from '../research/interactive-workbench.mjs';

test('a research result can be rerun with validated inputs and retained as new evidence',async()=>{
  const records=new Map([['ev_0123456789abcdef',{tool:'option_chain',args:{underlying:'BTC'}}]]),calls=[];
  const evidence={get:id=>{if(!records.has(id))throw Error('missing evidence');return records.get(id)},put:record=>{calls.push(record);return 'ev_aaaaaaaaaaaaaaaa'}};
  const tools=[{name:'option_chain',description:'Options chain',inputSchema:{type:'object',properties:{underlying:{type:'string',enum:['BTC','ETH']}},required:['underlying'],additionalProperties:false},handler:async args=>({kind:'option_chain',underlying:args.underlying})}];
  const run=createInteractiveWorkbench({tools,evidence});
  const form=await run({action:'describe',evidence_id:'ev_0123456789abcdef'});assert.deepEqual(form.args,{underlying:'BTC'});
  const next=await run({action:'run',evidence_id:'ev_0123456789abcdef',thread_id:'thread-1',args:{underlying:'ETH'}});
  assert.equal(next.data.underlying,'ETH');assert.equal(next.evidence_id,'ev_aaaaaaaaaaaaaaaa');assert.equal(calls[0].threadId,'thread-1');assert.deepEqual(calls[0].args,{underlying:'ETH'});
  await assert.rejects(run({action:'run',evidence_id:'ev_0123456789abcdef',args:{underlying:'DOGE'}}),/must be one of/);
  assert.equal(calls.length,1,'invalid inputs never run or create evidence');
});

test('tools outside the read-only workbench allowlist cannot run',async()=>{
  const run=createInteractiveWorkbench({tools:[{name:'save_card',handler:()=>{throw Error('must not run')}}],evidence:{get:()=>({tool:'save_card',args:{}})}});
  await assert.rejects(run({action:'run',evidence_id:'ev_0123456789abcdef',args:{}}),/does not support/);
});
