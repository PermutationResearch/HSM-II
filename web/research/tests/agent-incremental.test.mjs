import 'node:test'; // Declares the runner these top-level asserts run under, for scripts/ci-suite-inventory.mjs.
import assert from 'node:assert/strict';
import {runAgentTurn} from '../core/local-research-agent.mjs';
import {createVisualTool} from '../core/json-runtime/visual-catalog.mjs';
import test from 'node:test';

test('agent streams text early and draws visuals from handles', async () => {
// visualize_data takes a handle (2026-11-10): the rows come from the stored result, so the model streams no rows and
// nothing is previewed from its typing; the visual is drawn from the handle as soon as the call lands.
const stored={ev_00000000000000b1:{tool:'example_rows',payload:{source:'User example',rows:[{label:'A',value:1},{label:'B',value:2}]}}};
const evidence={get:id=>{if(!stored[id])throw new Error('No evidence '+id);return stored[id]}};
const visual={evidence_id:'ev_00000000000000b1',title:'Example'};
const events=[];let call=0;
await runAgentTurn({question:'Show example',tools:[createVisualTool({evidence})],emit:e=>events.push(e),modelCall:async(_input,{onDelta})=>{
 if(call++===0){const data=JSON.stringify({content:'',tool_calls:[{name:'visualize_data',arguments_json:JSON.stringify(visual)}]});for(const c of data)onDelta(c);return {content:'',tool_calls:[{function:{name:'visualize_data',arguments:visual}}]};}
 const data=JSON.stringify({content:'Here is the result.',tool_calls:[]});for(const c of data)onDelta(c);return {content:'Here is the result.',tool_calls:[]};
}});
const drawn=events.filter(e=>e.type==='ui_spec').at(-1)?.spec?.elements?.root?.props;assert.equal(drawn?.kind,'bar','the stored rows are drawn as the comparison they are');assert.ok(!events.some(e=>e.type==='visual_preview'),'no rows are previewed from model typing');assert.ok(events.some(e=>e.type==='answer_preview'&&e.text==='Here'),'answer is delivered incrementally');assert.equal(events.at(-1).text,'Here is the result.');
const guarded=[];await runAgentTurn({question:'Price?',tools:[],emit:e=>guarded.push(e),modelCall:async(_,{onDelta})=>{for(const c of JSON.stringify({content:'The price is 123.',tool_calls:[]}))onDelta(c);return {content:'The price is 123.',tool_calls:[]}}});assert.ok(!guarded.some(e=>e.type==='answer_preview'&&/\d/.test(e.text)),'unverified numbers never appear in provisional prose');assert.ok(!/\d/.test(guarded.at(-1).text)&&/unverified figure/.test(guarded.at(-1).text),'the unverified number is removed and marked (brief §14: claims, not whole drafts)');
const direct=[];await runAgentTurn({question:'chart',tools:[],emit:e=>direct.push(e),modelCall:async(_,{onDelta,onReset})=>{onReset();for(const c of JSON.stringify({arguments_json:visual,name:'visualize_data'}))onDelta(c);onReset();for(const c of JSON.stringify({content:'Done.',tool_calls:[]}))onDelta(c);return {content:'Done.',tool_calls:[]}}});assert.ok(!direct.some(e=>e.type==='visual_preview'),'a handle in a direct argument block is not previewed');assert.ok(direct.some(e=>e.type==='answer_preview'&&e.text==='Done'),'a new structured block resets the decoder');
const wrapped=[];await runAgentTurn({question:'Hello',tools:[],emit:e=>wrapped.push(e),modelCall:async(_,{onDelta})=>{for(const c of JSON.stringify({arguments_json:{content:'Hello there.',tool_calls:[]}}))onDelta(c);return {content:'Hello there.',tool_calls:[]}}});assert.ok(wrapped.some(e=>e.type==='answer_preview'&&e.text==='Hello'),'Claude structured-output wrapper streams the answer');
console.log('Agent streams text before provider completion and draws visuals from handles; numerical guard preserved');
});
