import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync,writeFileSync,rmSync} from 'node:fs';
import {join} from 'node:path';
import {tmpdir} from 'node:os';
import {createResearchJobs} from '../research-jobs.mjs';
import {researchTools} from '../research-mcp.mjs';
import {handleMcpMessage} from '../agent-mcp.mjs';
import {DatabaseSync} from 'node:sqlite';
import {presentationHints} from '../../research/core/presentation-hints.mjs';
import {validateVisual} from '../../research/core/json-runtime/visual-catalog.mjs';
import {backupResearchStores} from '../research/backup.mjs';
import {runAgentTurn} from '../../research/core/local-research-agent.mjs';
import {spawn} from 'node:child_process';

test('threshold experiment retains fold evidence and replays after source removal',async()=>{
 const dir=mkdtempSync(join(tmpdir(),'threshold-experiment-')),base=1577836800,iso=n=>new Date(n*1000).toISOString(),file=join(dir,'ledger.json');let jobs;
 try{
  writeFileSync(file,JSON.stringify({decisions:Array.from({length:30},(_,i)=>({symbol:'SYNTHETIC',decision_at:iso(base+i*100),factors:{x:{value:i%5,available_at:iso(base+i*100),source:'synthetic test fixture'}},outcome:{return_pct:i%3,benchmark_return_pct:0,horizon_end:iso(base+i*100+20),observed_at:iso(base+i*100+20),benchmark_observed_at:iso(base+i*100+20)}}))}));
  const path=join(dir,'research.sqlite');jobs=createResearchJobs({dbPath:path,storePath:join(dir,'unused')});let server={tools:researchTools(jobs,{thelma:file})};
  const call=async(name,args)=>{const response=await handleMcpMessage({jsonrpc:'2.0',id:1,method:'tools/call',params:{name,arguments:args}},server);assert.equal(response.result?.isError,false,JSON.stringify(response));return response.result.structuredContent};
  const request={features:[{id:'x'}],folds:[{start:base+1000,end:base+1500},{start:base+1500,end:base+2000}],holdout_start:base+2000,evaluated_at:base+4000,seed:2,trials:10,min_samples:1};
  const saved=await call('save_threshold_experiment',{product:'thelma',question:'Synthetic threshold test',request_json:JSON.stringify(request)});assert.equal(saved.result.schema,'research-optimization/v1');assert.ok(saved.result.candidates[0].folds.length);assert.match(saved.snapshot.sha256,/^[a-f0-9]{64}$/);
  const audit=await call('audit_threshold_search',{id:saved.id});assert.equal(audit.draws.length,request.trials);assert.equal(audit.eligible_candidates,saved.result.eligible_candidates);assert.ok(audit.draws.some(draw=>draw.retained_ranks.includes(1)));assert.equal(audit.draws.filter(draw=>draw.eligible).length,saved.result.eligible_candidates);assert.deepEqual(audit.draws.find(draw=>draw.rank===1).folds,saved.result.candidates[0].folds);assert.equal(audit.snapshot_sha256,saved.snapshot.sha256);assert.match(audit.audit_engine.sha256,/^[a-f0-9]{64}$/);assert.ok(validateVisual(presentationHints('audit_threshold_search',audit).available[0].visual));
  const trial=await call('inspect_threshold_trial',{id:saved.id,draw:10});assert.deepEqual(trial.trial,audit.draws[9]);assert.equal(trial.snapshot_sha256,saved.snapshot.sha256);assert.match(trial.note,/not independent/i);
  const invalidTrial=await handleMcpMessage({jsonrpc:'2.0',id:7,method:'tools/call',params:{name:'inspect_threshold_trial',arguments:{id:saved.id,draw:11}}},server);assert.equal(invalidTrial.result.isError,true,'nonexistent draws are refused');
  const auditEvents=[];let auditTurn=0;await runAgentTurn({question:'Show search coverage for the saved study',tools:server.tools,emit:event=>auditEvents.push(event),modelCall:async({messages})=>{if(auditTurn++===0)return {tool_calls:[{function:{name:'audit_threshold_search',arguments:{id:saved.id}}}]};if(auditTurn===2){const hints=JSON.parse(messages.at(-1).content).presentation_hints;return {tool_calls:[{function:{name:'present_evidence_visual',arguments:{evidence_id:hints.evidence_id,visual_index:0}}}]}}return {content:'The search coverage is shown.'}}});assert.equal(auditEvents.filter(event=>event.type==='ui_spec'&&!event.partial).at(-1)?.spec.elements.root.props.title,'Threshold search coverage');
  const foldEvidence=await call('get_threshold_fold_evidence',{id:saved.id});assert.equal(foldEvidence.schema,'research-threshold-fold-evidence/v1');assert.equal(foldEvidence.rows.length,saved.result.candidates.length*request.folds.length);assert.equal(foldEvidence.rows[0].selected.samples,saved.result.candidates[0].folds[0].validation.samples);assert.ok(foldEvidence.rows[0].baseline.samples>=foldEvidence.rows[0].selected.samples);assert.equal(foldEvidence.outcome.unit,saved.result.outcome.unit);assert.match(foldEvidence.note,/feature.complete/i);
  const page=await call('list_threshold_fold_observations',{id:saved.id,rank:1,fold_index:0,limit:2});
  assert.equal(page.total,foldEvidence.rows[0].baseline.samples);assert.equal(page.total_selected,foldEvidence.rows[0].selected.samples);assert.equal(page.rows.length,2);assert.ok(page.rows.every(row=>Number.isFinite(row.inputs.x)&&typeof row.matched==='boolean'&&row.outcome_available_at<page.end));
  const pageVisual=presentationHints('list_threshold_fold_observations',page).available[0].visual;assert.ok(validateVisual(pageVisual));assert.equal(pageVisual.grid.records[0].outcome,page.rows[0].outcome);
  const inspected=await call('inspect_threshold_observation',{id:saved.id,entity:page.rows[0].entity,at:page.rows[0].at});assert.equal(inspected.snapshot_sha256,saved.snapshot.sha256);
  const foldVisual=presentationHints('get_threshold_fold_evidence',foldEvidence).available[0].visual;assert.ok(validateVisual(foldVisual));assert.equal(foldVisual.grid.records[0].baseline,foldEvidence.rows[0].baseline.samples);assert.equal(foldVisual.grid.records[0].positive,foldEvidence.rows[0].selected.positive_rate);
  const backup=await backupResearchStores({output:join(dir,'backup'),sources:{catalog:path},freeBytes:()=>1e12,minFree:1});assert.equal(backup.complete,true);
  await jobs.close();jobs=createResearchJobs({dbPath:path,storePath:join(dir,'unused')});server={tools:researchTools(jobs,{thelma:file})};rmSync(file);
  assert.deepEqual((await call('get_threshold_experiment',{id:saved.id})).result,saved.result);assert.equal((await call('list_threshold_experiments',{})).experiments[0].id,saved.id);
  const replay=await call('replay_threshold_experiment',{id:saved.id});assert.equal(replay.results_match,true);assert.equal(replay.engine_match,true);assert.match(replay.note,/not.*forward|not.*independent/i);
  const comparison=await call('compare_threshold_experiment',{id:saved.id});assert.deepEqual(comparison.holdout,saved.result.selection.holdout);assert.equal(comparison.baseline.holdout.samples,10);assert.equal(comparison.rule_feature_baseline.holdout.samples,10);assert.ok(validateVisual(presentationHints('compare_threshold_experiment',comparison).available[0].visual));
  const events=[];let turn=0;await runAgentTurn({question:'Compare the saved rule with its baseline',tools:server.tools,emit:event=>events.push(event),modelCall:async({messages})=>{if(turn++===0)return {tool_calls:[{function:{name:'compare_threshold_experiment',arguments:{id:saved.id}}}]};if(turn===2){const hints=JSON.parse(messages.at(-1).content).presentation_hints;return {tool_calls:[{function:{name:'present_evidence_visual',arguments:{evidence_id:hints.evidence_id,visual_index:0}}}]}}return {content:'The saved rule and its baselines are shown.'}}});assert.ok(events.some(event=>event.type==='ui_spec'&&!event.partial&&event.spec?.elements?.root?.props?.title==='Rule outcome comparison'));
  const child=spawn(process.execPath,['research/local-workspace-server.mjs'],{cwd:process.cwd(),env:{...process.env,MARKET_DESK_HOME:dir,MARKET_DESK_STORE:join(dir,'unused'),RESEARCH_WORKSPACE_PORT:'0'},stdio:['ignore','pipe','pipe']});
  try{const url=await new Promise((resolve,reject)=>{let text='';const timer=setTimeout(()=>reject(Error('Server did not start')),10000);child.on('error',reject);child.on('exit',code=>reject(Error(`Server exited ${code}`)));child.stdout.on('data',chunk=>{text+=chunk;const match=text.match(/Research workspace: (http:\/\/[^\s]+)/);if(match){clearTimeout(timer);resolve(match[1])}})});const open=await fetch(new URL(`threshold-experiment/${saved.id}`,url));assert.equal(open.status,200);assert.equal((await open.json()).id,saved.id);const response=await fetch(new URL('compare-threshold-experiment',url),{method:'POST',headers:{'content-type':'application/json',origin:new URL(url).origin},body:JSON.stringify({id:saved.id})});assert.equal(response.status,200);assert.deepEqual((await response.json()).holdout,saved.result.selection.holdout);}finally{child.kill();await new Promise(resolve=>child.once('exit',resolve))}
  assert.deepEqual((await call('list_threshold_fold_observations',{id:saved.id,rank:1,fold_index:0,limit:2})).rows,page.rows);
  const restored=createResearchJobs({dbPath:join(dir,'backup','catalog.sqlite'),storePath:join(dir,'unused')});try{const backupServer={tools:researchTools(restored,{})},response=await handleMcpMessage({jsonrpc:'2.0',id:3,method:'tools/call',params:{name:'replay_threshold_experiment',arguments:{id:saved.id}}},backupServer);assert.equal(response.result.isError,false,JSON.stringify(response));assert.equal(response.result.structuredContent.results_match,true,'backup includes the retained experiment snapshot');}finally{await restored.close()}
  assert.ok(presentationHints('get_threshold_experiment',saved).available.some(view=>view.window==='validation_folds'),'reopened experiments offer the actual fold view');
  const db=new DatabaseSync(path);db.prepare('UPDATE research_threshold_experiments SET dataset=? WHERE id=?').run('{}',saved.id);db.close();
  const altered=await handleMcpMessage({jsonrpc:'2.0',id:2,method:'tools/call',params:{name:'replay_threshold_experiment',arguments:{id:saved.id}}},server);assert.equal(altered.result.isError,true,'tampered snapshots cannot replay');
  const alteredAudit=await handleMcpMessage({jsonrpc:'2.0',id:6,method:'tools/call',params:{name:'audit_threshold_search',arguments:{id:saved.id}}},server);assert.equal(alteredAudit.result.isError,true,'tampered snapshots cannot be audited');
  const alteredTrial=await handleMcpMessage({jsonrpc:'2.0',id:8,method:'tools/call',params:{name:'inspect_threshold_trial',arguments:{id:saved.id,draw:1}}},server);assert.equal(alteredTrial.result.isError,true,'tampered snapshots cannot provide trial evidence');
  const alteredPage=await handleMcpMessage({jsonrpc:'2.0',id:4,method:'tools/call',params:{name:'list_threshold_fold_observations',arguments:{id:saved.id,rank:1,fold_index:0}}},server);assert.equal(alteredPage.result.isError,true,'tampered snapshots cannot provide fold observations');
  const alteredComparison=await handleMcpMessage({jsonrpc:'2.0',id:5,method:'tools/call',params:{name:'compare_threshold_experiment',arguments:{id:saved.id}}},server);assert.equal(alteredComparison.result.isError,true,'tampered snapshots cannot be compared');
 }finally{await jobs?.close();rmSync(dir,{recursive:true,force:true})}
});

test('HIP-4 shadow threshold search retains recorded midpoint assumptions',async()=>{
 const dir=mkdtempSync(join(tmpdir(),'threshold-shadow-'));let jobs;
 try{
  const file=join(dir,'shadow-1.jsonl'),events=[{type:'start',time:1000,coin:'#10',target:100,expiry:999999999},...Array.from({length:60},(_,i)=>({type:'book',time:(i+2)*300000,coin:'#10',data:{coin:'#10',levels:[[{px:String(.3+(i%5)*.02)}],[{px:String(.35+(i%5)*.02)}]]}}))];writeFileSync(file,events.map(JSON.stringify).join('\n')+'\n');
  jobs=createResearchJobs({dbPath:join(dir,'research.sqlite'),storePath:join(dir,'unused')});const server={tools:researchTools(jobs,{pineShadow:dir})};
  const call=async(name,args)=>{const response=await handleMcpMessage({jsonrpc:'2.0',id:1,method:'tools/call',params:{name,arguments:args}},server);assert.equal(response.result?.isError,false,JSON.stringify(response));return response.result.structuredContent};
  const request={source:{coin:'#10'},features:[{id:'midpoint'}],folds:[{start:6000,end:12000}],train_start:3000,holdout_start:12000,holdout_end:18000,embargo_seconds:300,evaluated_at:20000,seed:3,trials:10,min_samples:1};
  const saved=await call('save_threshold_experiment',{product:'pinechart_shadow_history',question:'Synthetic shadow threshold',request_json:JSON.stringify(request)});assert.equal(saved.result.schema,'research-optimization/v1');assert.match(saved.result.costs.description,/not.*model|no.*execution/i);
  const signal=await call('save_threshold_experiment_rule',{id:saved.id,name:'Synthetic shadow rule'});assert.deepEqual(signal.selection.rule,saved.result.selection.rule);const frozen=jobs.listWorkspace('pinechart_shadow_history').find(item=>item.id===signal.id).record;assert.equal(frozen.settings.train_start,request.train_start);assert.equal(frozen.settings.holdout_end,request.holdout_end);assert.equal(frozen.settings.embargo_seconds,request.embargo_seconds);assert.deepEqual(signal.selection.train,saved.result.selection.train,'frozen training evidence uses the search windows');assert.deepEqual(signal.selection.holdout,saved.result.selection.holdout,'frozen holdout evidence uses the search windows');const report=await call('review_shadow_rules',{});assert.equal(report.signals.find(item=>item.id===signal.id).forward.samples,0,'historical books are not forward outcomes');
  const boundary=Math.floor(Date.now()/300000)*300-900,db=new DatabaseSync(join(dir,'research.sqlite'));db.prepare('UPDATE workspace_catalog SET frozen_at=? WHERE id=?').run(boundary,signal.id);db.close();
  const later=[{type:'start',time:(boundary-1)*1000,coin:'#10',target:100,expiry:(boundary+3600)*1000},...[0,300,600].map((offset,i)=>({type:'book',time:(boundary+offset)*1000,coin:'#10',data:{coin:'#10',levels:[[{px:String(.4+i*.01)}],[{px:String(.45+i*.01)}]]}}))];
  writeFileSync(join(dir,'shadow-2.jsonl'),later.map(JSON.stringify).join('\n')+'\n');
  const monitored=(await call('review_shadow_rules',{})).signals.find(item=>item.id===signal.id);
  assert.deepEqual(monitored.rule,signal.selection.rule,'the monitor retains the exact frozen condition');
  assert.equal(monitored.observations,2,'a book at the freeze time is not a forward observation');
  assert.equal(monitored.latest.at,boundary+600);assert.equal(monitored.forward.eligible,1,'only a later observation with a matured next midpoint is eligible');
  assert.match(monitored.forward.unit??report.note,/not fills|not.*profit/i);
  const pulse=await call('research_market_pulse',{product:'pinechart_shadow_history'}),pulseSignal=pulse.signals.find(item=>item.id===signal.id);
  assert.equal(pulseSignal.condition,signal.selection.rule.map(rule=>`${rule.id} ${rule.op} ${rule.right_id??rule.value}`).join(' AND '));
  assert.equal(pulseSignal.state,monitored.latest.firing?'firing':'not_firing');
  await call('set_workspace_signal_retired',{product:'pinechart_shadow_history',id:signal.id,retired:true});
  assert.equal((await call('review_shadow_rules',{})).signals.some(item=>item.id===signal.id),false,'retired rules are not reviewed');
  await call('set_workspace_signal_retired',{product:'pinechart_shadow_history',id:signal.id,retired:false});
  const restarted=(await call('review_shadow_rules',{})).signals.find(item=>item.id===signal.id);
  assert.equal(restarted.observations,0,'pre-restore books do not enter the new forward period');assert.equal(restarted.forward.samples,0);
  rmSync(file);assert.equal((await call('replay_threshold_experiment',{id:saved.id})).results_match,true);
 }finally{await jobs?.close();rmSync(dir,{recursive:true,force:true})}
});
