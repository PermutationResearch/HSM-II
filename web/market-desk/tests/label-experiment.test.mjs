import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync,writeFileSync,rmSync} from 'node:fs';
import {join} from 'node:path';
import {tmpdir} from 'node:os';
import {DatabaseSync} from 'node:sqlite';
import {createResearchJobs} from '../research-jobs.mjs';
import {researchTools} from '../research-mcp.mjs';
import {handleMcpMessage} from '../agent-mcp.mjs';
import {presentationHints} from '../../research/core/presentation-hints.mjs';
import {validateVisual} from '../../research/core/json-runtime/visual-catalog.mjs';
import {runAgentTurn} from '../../research/core/local-research-agent.mjs';

test('research chat exposes label-study saving only when requested',async()=>{
 let saves=0;const tool={name:'save_label_experiment',description:'Fixture',inputSchema:{type:'object',properties:{}},handler:()=>{saves++;return {saved:true}}};
 const run=async question=>{let step=0;await runAgentTurn({question,tools:[tool],emit:()=>{},modelCall:async()=>step++?{content:'Done.'}:{tool_calls:[{function:{name:'save_label_experiment',arguments:{}}}]}})};
 await run('Inspect label results');assert.equal(saves,0);await run('Save this label study');assert.equal(saves,1);
});

test('saved time-zone study replays retained evidence after restart and rejects changed snapshots',async()=>{
 const dir=mkdtempSync(join(tmpdir(),'label-study-')),ledger=join(dir,'ledger.json'),dbPath=join(dir,'research.sqlite'),base=1577836800,iso=n=>new Date(n*1000).toISOString();let jobs;
 try{
  const decisions=Array.from({length:30},(_,i)=>{const at=base+i*100;return {symbol:'X',decision_at:iso(at),factors:{x:{value:i,available_at:iso(at),source:'fixture'}},outcome:{return_pct:i,benchmark_return_pct:0,horizon_end:iso(at+1),observed_at:iso(at+1),benchmark_observed_at:iso(at+1)}}});writeFileSync(ledger,JSON.stringify({decisions}));
  jobs=createResearchJobs({dbPath,storePath:join(dir,'unused')});
  const call=async(name,args)=>{const response=await handleMcpMessage({jsonrpc:'2.0',id:1,method:'tools/call',params:{name,arguments:args}},{tools:researchTools(jobs,{thelma:ledger})});if(response.result?.isError||response.error)throw Error(response.result?.content?.[0]?.text||JSON.stringify(response.error));return response.result.structuredContent};
  const request={features:[{id:'x'}],split:base+2000,evaluated_at:base+3100,target:{kind:'time_zones',entity:'X',intervals:[{start:base+100,end:base+300},{start:base+2100,end:base+2300}]}};
  const observed=await call('research_workspace',{product:'thelma',action:'labels',request_json:JSON.stringify(request)});
  await assert.rejects(()=>call('save_label_experiment',{product:'thelma',question:'Marked zones',request_json:JSON.stringify({...request,expected_source_sha256:'0'.repeat(64)})}),/source changed/i);
  const saved=await call('save_label_experiment',{product:'thelma',question:'Marked zones',request_json:JSON.stringify({...request,expected_source_sha256:observed.provenance.sha256})});assert.equal(saved.result.train.marked_outcomes.samples,2);assert.equal(saved.result.holdout.marked_outcomes.samples,2);assert.deepEqual(saved.result.target,request.target);assert.ok(presentationHints('get_label_experiment',saved).available.every(view=>validateVisual(view.visual)));
  const forest=await call('save_label_forest',{id:saved.id,question:'Train a label forest',folds:[{start:base+1000,end:base+2000}],seed:3,trees:4,min_samples:4,explain_samples:1});assert.equal(forest.parent_label_experiment_id,saved.id);assert.equal(forest.result.status,'exploratory');assert.deepEqual(forest.result.settings.target,request.target);assert.equal(forest.result.selection.train.positive_count,2);assert.equal(forest.result.selection.holdout.positive_count,2);assert.match(forest.result.note,/hindsight/i);
  const alteredResult=structuredClone(saved.result);alteredResult.train.marked_outcomes.mean=999;const alteredDb=new DatabaseSync(dbPath);alteredDb.prepare('UPDATE research_label_experiments SET result=? WHERE id=?').run(JSON.stringify(alteredResult),saved.id);await assert.rejects(()=>call('save_label_forest',{id:saved.id,question:'Changed study',folds:[{start:base+1000,end:base+2000}],seed:3,trees:4,min_samples:4}),/results changed/i);alteredDb.prepare('UPDATE research_label_experiments SET result=? WHERE id=?').run(JSON.stringify(saved.result),saved.id);alteredDb.close();
  const events=[];let step=0;await runAgentTurn({question:'Show my saved label study',tools:researchTools(jobs,{thelma:ledger}),emit:event=>events.push(event),modelCall:async({messages})=>{if(step++===0)return {tool_calls:[{function:{name:'get_label_experiment',arguments:{id:saved.id}}}]};if(step===2){const hints=JSON.parse(messages.at(-1).content).presentation_hints;return {tool_calls:[{function:{name:'present_evidence_visual',arguments:{evidence_id:hints.evidence_id,visual_index:1}}}]}}return {content:'Here is the recorded label study.'}}});const visual=events.filter(event=>event.type==='ui_spec').at(-1)?.spec;assert.equal(visual.elements.root.props.title,'Marked vs unmarked outcomes');assert.equal(visual.elements.root.props.grid.records[0].samples,2,'chat visual carries retained marked outcomes');
  await jobs.close();jobs=createResearchJobs({dbPath,storePath:join(dir,'unused')});writeFileSync(ledger,JSON.stringify({decisions:[]}));
  assert.equal((await call('list_label_experiments',{})).experiments[0].id,saved.id);assert.deepEqual((await call('get_label_experiment',{id:saved.id})).result,saved.result);
  const replay=await call('replay_label_experiment',{id:saved.id});assert.equal(replay.results_match,true);assert.equal(replay.engine_match,true);assert.deepEqual(replay.result,saved.result);
  assert.equal((await call('replay_forest_experiment',{id:forest.id})).results_match,true,'derived forest replays the retained label observations after source changes');
  const db=new DatabaseSync(dbPath);db.prepare('UPDATE research_label_experiments SET dataset=? WHERE id=?').run('{}',saved.id);db.close();await assert.rejects(()=>call('replay_label_experiment',{id:saved.id}),/fingerprint mismatch/i);
 }finally{await jobs?.close();rmSync(dir,{recursive:true,force:true})}
});
