import {test} from 'node:test';
import assert from 'node:assert/strict';
import {runAgentTurn} from '../research/local-research-agent.mjs';

test('prompt and tool fingerprints reflect stable instructions and authorized schemas',async()=>{
 async function run(memoryContext,tool){let request,manifest;await runAgentTurn({question:'Inspect the book',memoryContext,tools:[tool],emit:e=>{if(e.type==='context_manifest')manifest=e.data},modelCall:async input=>{request=input;return {content:'Ready.'}}});return {request,manifest}}
 const tool={name:'get_backpack_depth',description:'Depth',inputSchema:{type:'object',properties:{symbol:{type:'string'}}},handler:()=>({})};
 const a=await run('first conversation',tool),b=await run('second conversation',tool),c=await run('first conversation',{...tool,description:'Different schema identity'});
 assert.equal(a.request.messages[0].content,b.request.messages[0].content,'static system message does not change with memory');
 assert.ok(!a.request.messages[0].content.includes('first conversation'));
 assert.ok(a.request.messages.some(m=>m.content.includes('first conversation')));
 assert.equal(a.manifest.system_sha256,b.manifest.system_sha256);assert.equal(a.manifest.tools_sha256,b.manifest.tools_sha256);
 assert.notEqual(a.manifest.tools_sha256,c.manifest.tools_sha256);
 assert.match(a.manifest.system_sha256,/^[a-f0-9]{64}$/);assert.match(a.manifest.note,/not.*cache/i);
});
