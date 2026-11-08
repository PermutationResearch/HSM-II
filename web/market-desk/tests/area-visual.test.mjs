import {test} from 'node:test';
import assert from 'node:assert/strict';
import {validateVisual,createVisualTool,visualSpecStream} from '../research/json-runtime/visual-catalog.mjs';

test('area charts accept only complete chronological series and stream their values',()=>{
 const chart={kind:'area',title:'Research history',source:'Fixture',unit:'USD',rows:[{label:'start',at:100,value:2},{label:'end',at:300,value:4}]};
 assert.ok(validateVisual(chart));assert.ok(createVisualTool().inputSchema.properties.kind.enum.includes('area'));
 assert.equal(validateVisual({...chart,rows:[{label:'missing',at:100}]}),null);assert.equal(validateVisual({...chart,rows:[chart.rows[1],chart.rows[0]]}),null);assert.equal(validateVisual({...chart,rows:[chart.rows[0],{label:'undated',value:3}]}),null);
 const states=[...visualSpecStream(chart)];assert.equal(states.at(-1).elements.root.children.length,2);
});
