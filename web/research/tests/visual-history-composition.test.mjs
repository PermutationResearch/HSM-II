import 'node:test'; // Declares the runner these top-level asserts run under, for scripts/ci-suite-inventory.mjs.
import assert from 'node:assert/strict';
import {checkVisual,visualSpecStream} from '../core/json-runtime/visual-catalog.mjs';
import test from 'node:test';

test('batches long histories and validates visual compositions', () => {
const tool={handler:checkVisual};const base={title:'History',source:'Recorded fixture',unit:'USD'};
const rows=Array.from({length:1000},(_,i)=>({label:`Day ${i+1}`,value:i+1}));
const visual=tool.handler({...base,kind:'time_series',rows,summary:'Recorded observations',metrics:[{label:'Samples',value:'1000'}],source_url:'https://example.com/source'});
const patches=[],states=[...visualSpecStream(visual,p=>patches.push(p))];assert.equal(states.at(-1).elements.root.children.length,1000);assert.ok(states.length<=25,'long histories use bounded batches');assert.equal(states.at(-1).elements.root.props.metrics[0].value,'1000');assert.equal(patches.at(-1).path,'/elements');assert.throws(()=>tool.handler({...base,kind:'time_series',rows:[...rows,rows[0]]}),/Invalid/);assert.throws(()=>tool.handler({...base,kind:'time_series',rows:rows.slice(0,2),source_url:'javascript:alert(1)'}),/Invalid/);
for(const kind of ['donut','radar','waffle','sankey']){const data={...base,kind,rows:[{label:'One',group:'Source',value:60},{label:'Two',group:'Source',value:40}]};assert.equal(tool.handler(data).kind,kind);assert.throws(()=>tool.handler({...data,rows:[{label:'One',group:'Source',value:-1}]}),/Invalid/)}
assert.throws(()=>tool.handler({...base,kind:'sankey',rows:[{label:'No source',value:1}]}),/Invalid/);
console.log('Long histories batch into bounded snapshots; compositions and source metadata validate');
});
