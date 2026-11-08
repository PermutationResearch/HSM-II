import {test} from 'node:test';
import assert from 'node:assert/strict';
import {validateVisual,createVisualTool,visualSpecStream} from '../research/json-runtime/visual-catalog.mjs';

test('stacked areas require complete aligned nonnegative series',()=>{
 const rows=[{label:'T1',at:100,group:'A',value:2},{label:'T1',at:100,group:'B',value:3},{label:'T2',at:200,group:'A',value:4},{label:'T2',at:200,group:'B',value:0}],chart={kind:'stacked_area',title:'Composition',source:'Fixture',unit:'USD',rows};
 assert.ok(validateVisual(chart));assert.ok(createVisualTool().inputSchema.properties.kind.enum.includes('stacked_area'));assert.equal([...visualSpecStream(chart)].at(-1).elements.root.children.length,4);
 assert.equal(validateVisual({...chart,rows:rows.map(r=>({...r,value:1e308}))}),null);assert.equal(validateVisual({...chart,rows:rows.slice(0,3)}),null);assert.equal(validateVisual({...chart,rows:[...rows,rows[0]]}),null);assert.equal(validateVisual({...chart,rows:rows.map((r,i)=>i===1?{...r,at:101}:r)}),null);assert.equal(validateVisual({...chart,rows:rows.map((r,i)=>i===1?{...r,value:-1}:r)}),null);
});
