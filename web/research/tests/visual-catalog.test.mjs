import 'node:test'; // Declares the runner these top-level asserts run under, for scripts/ci-suite-inventory.mjs.
import assert from 'node:assert/strict';
import {checkVisual,createVisualTool,visualSpecStream} from '../core/json-runtime/visual-catalog.mjs';
import test from 'node:test';

test('supports progressive charts, streaming thresholds, and validated visual inputs', async () => {
const tool={handler:checkVisual},input={kind:'bar',title:'Comparison',source:'Illustrative test',unit:'ms',rows:[{label:'A',value:2},{label:'B',value:-1}]};
const result=tool.handler(input);assert.equal(result.kind,'bar');const snapshots=[...visualSpecStream(result)];assert.ok(snapshots.some(s=>s.elements?.root?.children?.length===1),'first datum streams independently');assert.equal(snapshots.at(-1).elements.root.children.length,2);assert.throws(()=>tool.handler({...input,rows:[{label:'bad',value:Infinity}]}),/Invalid/);assert.throws(()=>tool.handler({...input,source:''}),/Invalid/);console.log('visual catalog: bounded data and incremental states passed');
const {runAgentTurn}=await import('../core/local-research-agent.mjs');
const events=[];let calls=0;const evidence={get:()=>({tool:'fixture_rows',payload:{source:input.source,rows:input.rows}})};await runAgentTurn({question:'Show my chart',tools:[createVisualTool({evidence})],history:[],emit:e=>events.push(e),modelCall:async()=>++calls===1?{content:'',tool_calls:[{function:{name:'visualize_data',arguments:{evidence_id:'ev_00000000000000d1'}}}]}:{content:'Here is the chart.'}});
assert.ok(events.some(e=>e.type==='ui_spec'&&e.partial&&e.spec.elements?.root?.children?.length===1),'real tool call streams the first visual row');assert.equal(events.filter(e=>e.type==='ui_spec').at(-1)?.partial,false,'last visual snapshot is complete');console.log('visual catalog: agent tool streams visual states passed');

const examples=[{kind:'time_series',rows:[{label:'d1',value:1}]},{kind:'candlestick',rows:[{label:'d1',open:1,high:3,low:0,close:2}]},{kind:'scatter',rows:[{label:'a',x:1,y:2}]},{kind:'waterfall',rows:[{label:'start',value:100},{label:'fee',value:-2}]},{kind:'heatmap',rows:[{label:'AM',group:'Mon',value:3}]}];
for(const example of examples){const result=tool.handler({...input,...example});assert.equal([...visualSpecStream(result)].at(-1).elements.root.children.length,example.rows.length)}
assert.throws(()=>tool.handler({...input,kind:'candlestick',rows:[{label:'invalid',open:10,high:9,low:1,close:5}]}),/Invalid/);
assert.throws(()=>tool.handler({...input,kind:'scatter',rows:[{label:'missing',x:2}]}),/Invalid/);
assert.throws(()=>tool.handler({...input,kind:'heatmap',rows:[{label:'missing',value:2}]}),/Invalid/);
console.log('research visuals: inputs validated and streamed');

const extended=tool.handler({...input,kind:'candlestick',moving_average:3,observed_at:'2026-11-06',assumptions:'No fees',rows:[{label:'d1',open:1,high:3,low:0,close:2}]});
assert.equal([...visualSpecStream(extended)].at(-1).elements.root.props.moving_average,3);
assert.throws(()=>tool.handler({...input,kind:'scatter',rows:[{label:'bad',x:1,y:2,size:-1}]}),/Invalid/);
assert.deepEqual(tool.handler({...input,kind:'treemap',rows:[{label:'file',value:2,path:['src','charts']}]}).rows[0].path,['src','charts']);
});
