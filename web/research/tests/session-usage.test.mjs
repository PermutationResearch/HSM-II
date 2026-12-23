import {test} from 'node:test';
import assert from 'node:assert/strict';
import {sessionUsage} from '../memory/session-usage.mjs';
test('parent and child calls, including failed attempts, count once and preserve unknown usage',()=>{
 const turns=[{id:'parent',status:'finished'},{id:'child',parent_turn_id:'parent',status:'finished'}];
 const call=(id,input,output,ok=true)=>({call_id:id,input_tokens:input,cached_input_tokens:2,output_tokens:output,ok});
 const steps=[
  {turn_id:'parent',key:'a',status:'done',value:JSON.stringify({records:[call('p',10,5)]})},
  {turn_id:'parent',key:'same-receipt',status:'done',value:JSON.stringify({records:[call('p',10,5)]})},
  {turn_id:'child',key:'retry',status:'done',value:JSON.stringify({records:[call('c1',20,3,false)]})},
  {turn_id:'child',key:'answer',status:'done',value:JSON.stringify({records:[call('c2',30,4)]})},
 ];
 const result=sessionUsage({turns,steps});assert.equal(result.calls.length,3);assert.equal(result.totals.input_tokens,60);assert.equal(result.totals.output_tokens,12);assert.equal(result.totals.cache_write_input_tokens,null);
 const running=sessionUsage({turns:[turns[0],{...turns[1],status:'running'}],steps});assert.equal(running.settled,false);assert.deepEqual(running.pending_turn_ids,['child']);assert.equal(running.totals.input_tokens,null);assert.equal(running.known_subtotals.input_tokens,60);
 const interrupted=sessionUsage({turns,steps:[...steps,{turn_id:'child',key:'pending',status:'pending',value:null}]});
 assert.equal(interrupted.totals.input_tokens,null);assert.equal(interrupted.known_subtotals.input_tokens,60);assert.equal(interrupted.unknown_call_counts.input_tokens,1);
});
