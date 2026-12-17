import assert from 'node:assert/strict';
import {mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
const {createChatMemory}=await import(process.env.CHAT_MEMORY_MODULE||'../research/chat-memory.mjs');
const home=mkdtempSync(join(tmpdir(),'research-memory-test-'));
const id='c407a306-cb3d-4726-bc7c-6572bb8b37cf';
const modelCall=async()=>({content:'summary'});
try{
 let store=createChatMemory({home,modelCall}),memory=store.open(id);
 memory.append([{kind:'user',text:'Investigate NVDA pool quote gap.'},{kind:'talk',text:'I will compare the two rules.'}]);
 // A summary the compressor fails on is replaced for good by a cut of the message, so the desk keeps the engine's patience: a brief outage must not cost a summary.
 const {DEFAULT_LIMITS}=await import('../../research/memory/memory-core.mjs');assert.deepEqual({attempts:memory.limits.attempts,retryMs:memory.limits.retryMs},{attempts:DEFAULT_LIMITS.attempts,retryMs:DEFAULT_LIMITS.retryMs},'the desk waits out a short compressor outage as the engine does');
 await memory.settle();assert.match(memory.render(),/NVDA/);assert.match(memory.zoom(0,1),/Investigate NVDA/);store.close();
 store=createChatMemory({home,modelCall});memory=store.open(id);await memory.settle();assert.equal(memory.log.length,2,'messages survive reopening');assert.match(memory.zoom(0,1),/NVDA/,'zoom recovers original message');
 const market={kind:'asset_comparison',asset:'btc',benchmark:'eth',rows:[{time:'2025-01-01',asset_index:100,benchmark_index:100}],source:'fixture'};
 const score={holdout:{mean:0.2,samples:2,eligible:3},baseline:{holdout:{mean:0.1}},outcome:{unit:'pct'}};
 const comparison={question:'Compare',product:'trenches',result:{alternatives:[{name:'Rule',score}]}};
 const visual={kind:'data_grid',title:'Saved evidence',source:'Fixture',unit:'pct',grid:{columns:[{key:'mean',label:'Mean'}],records:[{mean:.42}]}};
 const review={product:'polymarket_watch_rules',checked_at:1700000000,signals:[{id:'signal-1',name:'Example',token_id:'123',status:'ok',rule:[{id:'midpoint',op:'>',value:.5}],features:[{id:'midpoint'}],latest:{at:1700000000,firing:true},forward:{samples:1,mean:.01}}]};
 memory.append([{kind:'user',text:'Compare saved research'},{kind:'tool',text:JSON.stringify({name:'compare_crypto_assets',payload:market})},{kind:'tool',text:JSON.stringify({name:'get_research_comparison',payload:comparison})},{kind:'tool',text:JSON.stringify({name:'get_research_comparison',payload:comparison})},{kind:'tool',text:JSON.stringify({name:'get_research_comparison',payload:{result:{alternatives:[]}}})},{kind:'tool',text:JSON.stringify({name:'present_evidence_visual',payload:visual})},{kind:'tool',text:JSON.stringify({name:'present_evidence_visual',payload:{kind:'invalid'}})},{kind:'tool',text:JSON.stringify({name:'review_polymarket_rules',payload:review})},{kind:'talk',text:'Done.'}]);
 await memory.settle();store.close();store=createChatMemory({home,modelCall});memory=store.open(id);
 const restored=store.list().threads.find(t=>t.id===id).turns.at(-1).events;
 assert.deepEqual(restored.find(e=>e.type==='asset_comparison')?.data,market,'asset comparison retains its interactive view on restart');
 assert.equal(restored.find(e=>e.type==='ui_spec')?.spec.elements.root.type,'ResearchComparison','saved comparison restores the registered renderer');
 assert.equal(restored.find(e=>e.type==='ui_spec')?.spec.elements['rule-0'].props.score.holdout.mean,0.2);
 assert.equal(new Set(restored.filter(e=>e.type==='ui_spec').map(e=>e.stream_id)).size,4,'separate visuals retain distinct views');
 assert.equal(restored.find(e=>e.type==='ui_spec'&&e.spec.elements.root.props.title==='Saved evidence')?.spec.elements.root.props.grid.records[0].mean,.42,'selected evidence visual survives restart with exact values');
 assert.equal(restored.find(e=>e.type==='ui_spec'&&e.spec.elements.root.props.title==='Polymarket forward rule monitor')?.spec.elements.root.props.grid.records[0].current,'Firing');
 assert.deepEqual(restored.find(e=>e.type==='evidence'&&e.name==='polymarket_rule_actions')?.data.signals,[{id:'signal-1',name:'Example'}],'restored monitor retains rule actions');
 assert.ok(restored.some(e=>e.type==='evidence'&&e.name==='present_evidence_visual'&&e.data.kind==='invalid'),'invalid visual retains original evidence');
 assert.ok(restored.some(e=>e.type==='evidence'&&e.data?.result?.alternatives?.length===0),'invalid legacy comparisons retain their original evidence');
 memory.append([{kind:'user',text:'unfinished turn'}]);const recovered=store.list().threads.find(t=>t.id===id);assert.ok(recovered.turns.at(-1).events.some(e=>e.type==='error'&&/interrupted/i.test(e.text)),'unfinished turns reopen as interrupted');assert.throws(()=>store.open('../escape'),/Invalid/);store.close();
 console.log('research chat memory: persistence and zoom passed');
}finally{rmSync(home,{recursive:true,force:true})}
