// These turns check which tools the agent is authorized to use by reading the full tool list, so the tool map
// (which shows only loaded groups) is off here; tests/tool-map.test.mjs checks permission with the map on.
import {test} from 'node:test';
import assert from 'node:assert/strict';
import { runAgentTurn as runWithOptions } from '../core/local-research-agent.mjs';
import { withEvidence } from './evidence-fixture.mjs';
const runAgentTurn = withEvidence(runWithOptions);

test('agent renders an exact validated visual from a current-turn evidence reference',async()=>{
 const payload={schema:'research-sensitivity/v1',product:'fixture',axes:[{id:'spread',op:'<=',thresholds:[1,2]}],cells:[[{samples:3,mean:.2},{samples:0,mean:null}]],outcome:{unit:'pct'},provenance:{source:'fixture'}};
 const tool={name:'research_workspace',description:'Fixture research',inputSchema:{type:'object',properties:{}},handler:()=>payload},events=[];let turn=0,reference;
 await runAgentTurn({toolMap:false,question:'Show the research evidence',tools:[tool],emit:event=>events.push(event),modelCall:async({messages,tools})=>{
  if(turn++===0){assert.ok(tools.some(item=>item.function.name==='present_evidence_visual'));assert.match(tools.find(item=>item.function.name==='present_evidence_visual').function.description,/avoid duplicating views marked already_displayed unless the user explicitly requests them/i,'the rule rides on its tool (tool notes, 2026-11-10)');return {tool_calls:[{function:{name:'research_workspace',arguments:{}}}]}}
  if(turn===2){const data=JSON.parse(messages.at(-1).content);reference=data.presentation_hints.evidence_id;assert.ok(reference);return {tool_calls:[{function:{name:'present_evidence_visual',arguments:{evidence_id:reference,visual_index:0}}}]}}
  return {content:'Here is the recorded evidence.'};
 }});
 const state=events.filter(event=>event.type==='ui_spec').at(-1);assert.ok(state,'selected visual is streamed');assert.equal(state.partial,false);assert.equal(state.spec.elements.root.props.grid.records[0].mean,.2);assert.equal(state.spec.elements.root.props.grid.records[1].mean,null);
 assert.deepEqual(events.find(event=>event.type==='evidence').data,payload,'original evidence is unchanged');
 let next=0;const later=[];await runAgentTurn({toolMap:false,question:'Show earlier evidence',tools:[],emit:event=>later.push(event),modelCall:async()=>next++===0?{tool_calls:[{function:{name:'present_evidence_visual',arguments:{evidence_id:reference,visual_index:0}}}]}:{content:'The earlier reference is unavailable.'}});assert.ok(later.some(event=>event.type==='error'&&/unavailable/i.test(event.text)));assert.ok(!later.some(event=>event.type==='ui_spec'),'references cannot cross turn boundaries');
});

test('unknown or out-of-range references cannot render a visual',async()=>{
 let turn=0;const events=[];
 await runAgentTurn({toolMap:false,question:'Show evidence',tools:[],emit:event=>events.push(event),modelCall:async()=>turn++===0?{tool_calls:[{function:{name:'present_evidence_visual',arguments:{evidence_id:'missing',visual_index:0}}}]}:{content:'No recorded visual is available.'}});
 assert.ok(events.some(event=>event.type==='error'&&/unavailable/i.test(event.text)));assert.ok(!events.some(event=>event.type==='ui_spec'));
});
