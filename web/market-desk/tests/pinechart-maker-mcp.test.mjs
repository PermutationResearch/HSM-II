// These turns check which tools the agent is authorized to use by reading the full tool list, so the tool map
// (which shows only loaded groups) is off here; tests/tool-map.test.mjs checks permission with the map on.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { homedir, tmpdir } from 'node:os';
import { join } from 'node:path';
import { gzipSync } from 'node:zlib';
import { researchTools } from '../research-mcp.mjs';
import { handleMcpMessage } from '../agent-mcp.mjs';
import { presentationHints } from '../../research/core/presentation-hints.mjs';
import { validateVisual } from '../../research/core/json-runtime/visual-catalog.mjs';
import { runAgentTurn } from '../../research/core/local-research-agent.mjs';
import { createChatMemory } from '../research/chat-memory.mjs';
import { createResearchJobs } from '../research-jobs.mjs';
import { DatabaseSync } from 'node:sqlite';
import { compareMakerExperiments } from '../research/pinechart-maker-comparison.mjs';

test('MCP and chat replay only an inspected named maker recording with explicit assumptions', async () => {
  const dir=await mkdtemp(join(tmpdir(),'maker-catalog-'));let jobs;
  try {
    const market={id:1,coin:'#10',target:100,title:'Fixture',expiry:1200000,quoteToken:'USDC'},events=[{type:'start',time:1000,market,source:'0xArchive',archiveTradeClassification:'direction-v1'},{type:'book',time:10000,market,book:{bid:.4,ask:.6,timestamp:10000}},{type:'book',time:30000,market,book:{bid:.45,ask:.55,timestamp:30000}},{type:'settlement',time:1200001,market,fraction:1}];
    await writeFile(join(dir,'classified-1.jsonl.gz'),gzipSync(events.map(JSON.stringify).join('\n')+'\n'));
    jobs=createResearchJobs({dbPath:join(dir,'research.sqlite'),storePath:join(dir,'unused')});
    const paths={pineMakerRecordings:dir,pineProject:process.env.PINECHART_RESEARCH_PROJECT||join(homedir(),'pinechart')};let tools=researchTools(jobs,paths);
    const call=async(name,args={})=>(await handleMcpMessage({jsonrpc:'2.0',id:1,method:'tools/call',params:{name,arguments:args}},{tools})).result;
    assert.equal((await call('list_pinechart_maker_recordings')).structuredContent.recordings[0].id,'1');
    const inspected=(await call('inspect_pinechart_maker_recording',{id:'1'})).structuredContent;
    const args={id:'1',expected_file_sha256:inspected.file_sha256,scenarios_json:JSON.stringify([{name:'base',latencyMs:100,fillFraction:.25,feeBps:10}])};
    const result=(await call('replay_pinechart_maker',args)).structuredContent;
    assert.equal(result.results[0].result.settled,true);
    assert.equal(result.recording.file_sha256,inspected.file_sha256);
    assert.ok(validateVisual(presentationHints('replay_pinechart_maker',result).available[0].visual));
    const shown=presentationHints('replay_pinechart_maker',result).available[0].visual.grid.records[0];
    assert.equal(shown.fees,result.results[0].result.fees);assert.equal(shown.hold_pairs,result.results[0].result.holdPairs);assert.equal(shown.no_trade,result.results[0].result.noTrade);
    assert.match(shown.settings,/midpoint/,'quote mode is visible when comparing policies');
    assert.equal(shown.warnings,'None recorded','absence of recorded warnings is explicit');
    const warned=structuredClone(result);warned.results[0].result.warnings=['Book data is incomplete'];
    assert.equal(presentationHints('replay_pinechart_maker',warned).available[0].visual.grid.records[0].warnings,'Book data is incomplete');
    delete warned.results[0].result.warnings;assert.equal(presentationHints('replay_pinechart_maker',warned).available[0].visual.grid.records[0].warnings,'Unavailable','missing warnings are not presented as a clean result');
    assert.equal((await call('replay_pinechart_maker',{...args,expected_file_sha256:'0'.repeat(64)})).isError,true,'a changed recording cannot be replayed');
    const pathReply=await handleMcpMessage({jsonrpc:'2.0',id:2,method:'tools/call',params:{name:'inspect_pinechart_maker_recording',arguments:{id:'../1'}}},{tools});
    assert.ok(pathReply.error||pathReply.result?.isError,'paths are not accepted as IDs');
    const emitted=[];let turn=0,stored;
    await runAgentTurn({toolMap:false,question:'Replay the inspected maker recording',tools,emit:event=>emitted.push(event),onTool:(name,args,payload)=>{if(name==='replay_pinechart_maker')stored={name,args,payload}},modelCall:async({tools:definitions})=>{assert.ok(definitions.some(tool=>tool.function.name==='replay_pinechart_maker'));return ++turn===1?{content:'',tool_calls:[{function:{name:'replay_pinechart_maker',arguments:args}}]}:{content:'This is a modeled replay with source gaps.'}}});
    const live=emitted.filter(event=>event.type==='ui_spec').at(-1)?.spec;
    assert.equal(live?.elements.root.props.title,'Pinechart modeled maker scenarios','chat shows the streamed scenario visual');
    const id='a1504cdd-152e-4544-90ef-fad4f0fc516a',memory=createChatMemory({home:dir,modelCall:async()=>({content:'Summary'})});
    memory.open(id).append([{kind:'user',text:'Replay the maker recording'},{kind:'tool',text:JSON.stringify(stored)},{kind:'talk',text:'Modeled replay.'}]);memory.close();
    const reopened=createChatMemory({home:dir,modelCall:async()=>({content:'Summary'})});
    try {const restored=reopened.list().threads.find(thread=>thread.id===id).turns[0].events.find(event=>event.type==='ui_spec');assert.deepEqual(restored?.spec.elements.root.props.grid.records,live.elements.root.props.grid.records,'reopening restores the exact recorded scenario table');} finally {reopened.close();}
    const invalid=[],badTool={name:'replay_pinechart_maker',inputSchema:{type:'object',properties:{}},handler:()=>({schema:'pinechart-maker-replay/v1',recording:{file_sha256:'x'},results:[null]})};let badTurn=0;
    await runAgentTurn({toolMap:false,question:'Review malformed evidence',tools:[badTool],emit:event=>invalid.push(event),modelCall:async()=>++badTurn===1?{content:'',tool_calls:[{function:{name:'replay_pinechart_maker',arguments:{}}}]}:{content:'The replay evidence is unavailable.'}});
    assert.ok(invalid.some(event=>event.type==='evidence'&&event.name==='replay_pinechart_maker'),'malformed visual data remains accessible as evidence');
    for(const [question,expected] of [['Review the maker replay',false],['Save the maker replay',true]])await runAgentTurn({toolMap:false,question,tools,emit:()=>{},modelCall:async({tools:definitions})=>{assert.equal(definitions.some(tool=>tool.function.name==='save_pinechart_maker_experiment'),expected,'saving requires an explicit request');return {content:'Ready.'}}});
    const saveArgs={...args,question:'Fixture experiment',expected_engine_sha256:result.engine.sha256};
    assert.equal((await call('save_pinechart_maker_experiment',{...saveArgs,expected_engine_sha256:'0'.repeat(64)})).isError,true,'changed engine cannot be silently saved');
    const saved=(await call('save_pinechart_maker_experiment',saveArgs)).structuredContent;
    assert.equal(saved.snapshot.sha256,inspected.file_sha256);
    const secondArgs={...saveArgs,question:'Slower policy',scenarios_json:JSON.stringify([{name:'slower',latencyMs:1000,fillFraction:.25,feeBps:10}])};
    const second=(await call('save_pinechart_maker_experiment',secondArgs)).structuredContent;
    const otherEngine=structuredClone(second);otherEngine.result.engine.node='different runtime';
    await assert.rejects(()=>compareMakerExperiments({project:paths.pineProject,ids:[saved.id,second.id],jobs:{getMakerExperiment:id=>id===saved.id?saved:otherEngine}}),/same recording and engine/,'different engines are refused before replay');
    await rm(join(dir,'classified-1.jsonl.gz'));
    await jobs.close();jobs=createResearchJobs({dbPath:join(dir,'research.sqlite'),storePath:join(dir,'unused')});tools=researchTools(jobs,paths);
    const replay=(await call('replay_pinechart_maker_experiment',{id:saved.id})).structuredContent;
    assert.equal(replay.engine_match,true);assert.equal(replay.results_match,true,'retained bytes replay after source removal');
    assert.equal((await call('get_pinechart_maker_experiment',{id:saved.id})).structuredContent.id,saved.id);
    const compared=(await call('compare_pinechart_maker_experiments',{ids:[saved.id,second.id]})).structuredContent;
    assert.equal(compared.results.length,2);assert.equal(compared.snapshot_sha256,saved.snapshot.sha256);assert.equal(compared.verification,'recomputed');
    assert.ok(validateVisual(presentationHints('replay_pinechart_maker',compared).available[0].visual),'verified comparison has a usable table');
    let comparisonTurn=0;const comparisonEvents=[];
    await runAgentTurn({toolMap:false,question:'Compare the saved maker experiments',tools,emit:event=>comparisonEvents.push(event),modelCall:async({tools:definitions})=>{assert.ok(definitions.some(tool=>tool.function.name==='compare_pinechart_maker_experiments'));return ++comparisonTurn===1?{content:'',tool_calls:[{function:{name:'compare_pinechart_maker_experiments',arguments:{ids:[saved.id,second.id]}}}]}:{content:'The scenarios are modeled.'}}});
    assert.equal(comparisonEvents.filter(event=>event.type==='ui_spec').at(-1)?.spec.elements.root.props.grid.records.length,2,'chat streams the verified comparison');
    const comparisonMemory=createChatMemory({home:dir,modelCall:async()=>({content:'Summary'})}),comparisonId='b1504cdd-152e-4544-90ef-fad4f0fc516a';
    comparisonMemory.open(comparisonId).append([{kind:'user',text:'Compare maker experiments'},{kind:'tool',text:JSON.stringify({name:'compare_pinechart_maker_experiments',payload:compared})},{kind:'talk',text:'Compared.'}]);comparisonMemory.close();
    const comparisonReopen=createChatMemory({home:dir,modelCall:async()=>({content:'Summary'})});try{assert.equal(comparisonReopen.list().threads.find(thread=>thread.id===comparisonId).turns[0].events.find(event=>event.type==='ui_spec').spec.elements.root.props.grid.records.length,2,'comparison reopens from saved chat evidence');}finally{comparisonReopen.close();}
    assert.equal((await call('compare_pinechart_maker_experiments',{ids:[saved.id,saved.id]})).isError,true,'duplicate experiments are refused');
    await jobs.close();jobs=null;let editing=new DatabaseSync(join(dir,'research.sqlite'));editing.prepare('UPDATE research_maker_experiments SET sha256=? WHERE id=?').run('0'.repeat(64),second.id);editing.close();
    jobs=createResearchJobs({dbPath:join(dir,'research.sqlite'),storePath:join(dir,'unused')});tools=researchTools(jobs,paths);
    assert.equal((await call('compare_pinechart_maker_experiments',{ids:[saved.id,second.id]})).isError,true,'different recording fingerprints cannot be compared');
    await jobs.close();jobs=null;editing=new DatabaseSync(join(dir,'research.sqlite'));editing.prepare('UPDATE research_maker_experiments SET sha256=? WHERE id=?').run(second.snapshot.sha256,second.id);editing.close();
    jobs=createResearchJobs({dbPath:join(dir,'research.sqlite'),storePath:join(dir,'unused')});tools=researchTools(jobs,paths);
    await jobs.close();jobs=null;const db=new DatabaseSync(join(dir,'research.sqlite'));db.prepare('UPDATE research_maker_experiments SET recording=? WHERE id=?').run(Buffer.from('altered'),saved.id);db.close();
    jobs=createResearchJobs({dbPath:join(dir,'research.sqlite'),storePath:join(dir,'unused')});tools=researchTools(jobs,paths);
    assert.equal((await call('replay_pinechart_maker_experiment',{id:saved.id})).isError,true,'altered retained bytes are rejected');
    assert.equal((await call('compare_pinechart_maker_experiments',{ids:[saved.id,second.id]})).isError,true,'a comparison cannot hide altered evidence');
  } finally {if(jobs)await jobs.close();await rm(dir,{recursive:true,force:true});}
});
