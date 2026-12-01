import {test} from 'node:test';
import assert from 'node:assert/strict';
import {runAgentTurn} from '../core/local-research-agent.mjs';

test('oversized evidence remains visible and can be retrieved in bounded chunks',async()=>{
 const payload={source:'Fixture source',observed_at:1234,unit:'USD',rows:Array.from({length:300},(_,i)=>({index:i,detail:'evidence '.repeat(15)}))};
 const events=[],calls=[],tools=[{name:'get_backpack_depth',description:'Fixture',inputSchema:{type:'object',properties:{}},handler:()=>payload}];let step=0,handle;
 await runAgentTurn({question:'Inspect this evidence',tools,emit:event=>events.push(event),modelCall:async({messages,tools:available})=>{
  if(step++===0)return {tool_calls:[{function:{name:'get_backpack_depth',arguments:{}}}]};
  if(step===2){const envelope=JSON.parse(messages.at(-1).content);assert.equal(envelope.source,'Fixture source');assert.equal(envelope.observed_at,1234);assert.equal(envelope.model_context_truncated,true);assert.ok(available.some(t=>t.function.name==='inspect_turn_evidence'));handle=envelope.evidence_id;return {tool_calls:[{function:{name:'inspect_turn_evidence',arguments:{evidence_id:handle,offset:0,limit:100}}}]};}
  calls.push(JSON.parse(messages.at(-1).content));return {content:'Evidence is available.'};
 }});
 assert.equal(events.find(e=>e.name==='get_backpack_depth').data.rows.length,300,'display receives complete evidence');
 assert.equal(calls[0].evidence_id,handle);assert.equal(calls[0].fragment.length,100);assert.equal(calls[0].next_offset,100);
 assert.equal(calls[0].fragment,JSON.stringify(payload).slice(0,100));
 assert.equal(calls[0].provenance.parent_evidence_id,handle);
 assert.deepEqual(calls[0].provenance.contexts[0].source,{source:'Fixture source'});
 assert.deepEqual(calls[0].provenance.contexts[0].timestamps,{observed_at:1234});
 assert.deepEqual(calls[0].provenance.contexts[0].units,{unit:'USD'});
});

test('funding synthesis retains source, realized units, interval and incomplete coverage',async()=>{
 const coverage={requested_from:100,requested_to:10000,first_payment:3600,last_payment:7200,payments:2,partial:true,missing_intervals:1};
 const payload={kind:'perp_funding',venue:'hyperliquid',symbol:'BTC',source:'Native venue',unit:'decimal per payment',rate_type:'realized',interval_hours:1,interval_basis:'hourly schedule',coverage,history:[{time:3600,rate:0.0001},{time:7200,rate:0.0002}]};let step=0,seen;
 await runAgentTurn({question:'Compare realized funding',emit:()=>{},toolMap:false,tools:[{name:'get_funding',inputSchema:{type:'object'},handler:async()=>payload}],modelCall:async({messages})=>{if(!step++)return {tool_calls:[{function:{name:'get_funding',arguments:{}}}]};seen=JSON.parse(messages.at(-1).content);return {content:'Recorded coverage is incomplete.'}}});
 assert.deepEqual(seen.coverage,coverage);assert.equal(seen.interval_hours,1);assert.equal(seen.unit,'decimal per payment');assert.equal(seen.rate_type,'realized');assert.equal(seen.source,'Native venue');assert.equal(seen.history,undefined,'the summary keeps coverage without duplicating the full history');
});
