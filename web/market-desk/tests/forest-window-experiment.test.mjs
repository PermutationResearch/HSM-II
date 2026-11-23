import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync,writeFileSync,rmSync} from 'node:fs';
import {join} from 'node:path';
import {tmpdir} from 'node:os';
import {createResearchJobs} from '../research-jobs.mjs';
import {researchTools} from '../research-mcp.mjs';
import {handleMcpMessage} from '../agent-mcp.mjs';
import {DatabaseSync} from 'node:sqlite';

test('saved shadow forest carries its fixed windows through path evidence and monitoring',async()=>{
 const dir=mkdtempSync(join(tmpdir(),'forest-window-'));let jobs;
 try{
  const events=[{type:'start',time:1000,coin:'#10',target:100,expiry:999999999},...Array.from({length:60},(_,i)=>({type:'book',time:(i+2)*300000,coin:'#10',data:{coin:'#10',levels:[[{px:String(.3+(i%5)*.02)}],[{px:String(.35+(i%5)*.02)}]]}}))];
  writeFileSync(join(dir,'shadow-1.jsonl'),events.map(JSON.stringify).join('\n')+'\n');
  jobs=createResearchJobs({dbPath:join(dir,'research.sqlite'),storePath:join(dir,'unused')});const server={tools:researchTools(jobs,{pineShadow:dir})};
  const call=async(name,args)=>{const reply=await handleMcpMessage({jsonrpc:'2.0',id:1,method:'tools/call',params:{name,arguments:args}},server);assert.equal(reply.result?.isError,false,JSON.stringify(reply));return reply.result.structuredContent};
  const request={source:{coin:'#10'},monitor_source_id:'untrusted caller input',features:[{id:'midpoint'}],folds:[{start:6000,end:12000}],train_start:1500,holdout_start:12000,holdout_end:16500,embargo_seconds:300,evaluated_at:20000,seed:3,trees:12,min_samples:4,explain_samples:0,target:{op:'>',threshold:0}};
  const saved=await call('save_forest_experiment',{product:'pinechart_shadow_history',question:'Fixed-window shadow forest',request_json:JSON.stringify(request)});
  const index=saved.result.selection.rule_paths.findIndex(path=>path.conditions.length<=2&&new Set(path.conditions.map(condition=>condition.id)).size===path.conditions.length);assert.ok(index>=0);
  const path=await call('score_forest_path',{id:saved.id,path_index:index});assert.equal(path.baseline.train.samples,saved.result.selection.train.samples);assert.equal(path.baseline.holdout.samples,saved.result.selection.holdout.samples);assert.equal(path.settings.holdout_end,request.holdout_end);
  const invoke=async(target)=>handleMcpMessage({jsonrpc:'2.0',id:2,method:'tools/call',params:{name:'save_shadow_forest_rule',arguments:{id:saved.id,path_index:index,name:'Must not freeze'}}},target);
  const other=mkdtempSync(join(tmpdir(),'other-shadow-'));try{const changedSource=await invoke({tools:researchTools(jobs,{pineShadow:other})});assert.equal(changedSource.result?.isError,true,'a different recording source cannot receive the rule');}finally{rmSync(other,{recursive:true,force:true})}
  const db=new DatabaseSync(join(dir,'research.sqlite'));try{
   const altered=structuredClone(saved.result);altered.selection.rule_paths[index].conditions[0].value+=1;
   db.prepare('UPDATE research_forest_experiments SET result=? WHERE id=?').run(JSON.stringify(altered),saved.id);
   assert.equal((await invoke(server)).result?.isError,true,'a changed saved model cannot be frozen');
   db.prepare('UPDATE research_forest_experiments SET result=?,engine=? WHERE id=?').run(JSON.stringify(saved.result),JSON.stringify({...saved.snapshot.engine,sha256:'0'.repeat(64)}),saved.id);
   assert.equal((await invoke(server)).result?.isError,true,'a different calculation engine cannot freeze the rule');
   db.prepare('UPDATE research_forest_experiments SET engine=? WHERE id=?').run(JSON.stringify(saved.snapshot.engine),saved.id);
  }finally{db.close()}
  assert.equal(jobs.listWorkspace('pinechart_shadow_history').length,0,'rejected freezes leave no monitored rule');
  const signal=await call('save_shadow_forest_rule',{id:saved.id,path_index:index,name:'Windowed path'});const record=jobs.listWorkspace('pinechart_shadow_history').find(row=>row.id===signal.id).record;assert.equal(record.settings.train_start,request.train_start);assert.equal(record.settings.holdout_end,request.holdout_end);assert.equal(record.settings.embargo_seconds,request.embargo_seconds);assert.equal((await call('replay_forest_experiment',{id:saved.id})).results_match,true);
 }finally{await jobs?.close();rmSync(dir,{recursive:true,force:true})}
});
