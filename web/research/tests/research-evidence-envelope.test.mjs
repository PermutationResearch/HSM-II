import {test} from 'node:test';
import assert from 'node:assert/strict';
import { runAgentTurn as runWithOptions } from '../core/local-research-agent.mjs';
import { withEvidence } from './evidence-fixture.mjs';
const runAgentTurn = withEvidence(runWithOptions);

test('oversized evidence remains visible and can be retrieved in bounded chunks',async()=>{
 const payload={source:'Fixture source',observed_at:1234,unit:'USD',rows:Array.from({length:300},(_,i)=>({index:i,detail:'evidence '.repeat(15)}))};
 const events=[],calls=[],tools=[{name:'get_backpack_depth',description:'Fixture',inputSchema:{type:'object',properties:{}},handler:()=>payload}];let step=0,handle;
 await runAgentTurn({question:'Inspect this evidence',tools,emit:event=>events.push(event),modelCall:async({messages,tools:available})=>{
  if(step++===0)return {tool_calls:[{function:{name:'get_backpack_depth',arguments:{}}}]};
  if(step===2){const envelope=JSON.parse(messages.at(-1).content);assert.equal(envelope.source,'Fixture source');assert.equal(envelope.observed_at,1234);assert.equal(envelope.model_context_truncated,true);assert.ok(available.some(t=>t.function.name==='inspect_turn_evidence'));handle=envelope.evidence_id;return {tool_calls:[{function:{name:'inspect_turn_evidence',arguments:{evidence_id:handle,offset:0,limit:100}}}]};}
  calls.push(JSON.parse(messages.at(-1).content));return {content:'Evidence is available.'};
 }});
 assert.equal(events.find(e=>e.name==='get_backpack_depth').data.rows.length,300,'display receives complete evidence');
 assert.equal(calls[0].source_evidence_id,handle);assert.equal(calls[0].fragment.length,100);assert.equal(calls[0].next_offset,100);
 assert.equal(calls[0].fragment,JSON.stringify(payload).slice(0,100));
});
