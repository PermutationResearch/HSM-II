import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {DatabaseSync} from 'node:sqlite';
import {createResearchJobs} from '../research-jobs.mjs';
import {researchTools} from '../research-mcp.mjs';

test('recorded watch zones save and replay only against the reviewed source',async()=>{
 const dir=mkdtempSync(join(tmpdir(),'watch-zones-'));let jobs;
 try{
  const now=Math.floor(Date.now()/1000), dbPath=join(dir,'research.sqlite');
  jobs=createResearchJobs({dbPath,storePath:join(dir,'unused')});
  const watch=jobs.createPolymarketWatch({token_id:'123',name:'Fixture',threshold:.5,op:'>'});
  const db=new DatabaseSync(dbPath);db.prepare('update polymarket_watches set frozen_at=? where id=?').run(now-19000,watch.id);db.close();
  for(let i=0;i<60;i++){const bid=.2+(i%5)*.02;jobs.recordPolymarketBook(watch.id,{kind:'polymarket_book',token_id:'123',observed_at:now-18000+i*300,best_bid:bid,best_ask:bid+.02})}
  const tools=researchTools(jobs,{}),call=(name,args)=>tools.find(t=>t.name===name).handler(args);
  const entity=`123:watch:${watch.id}:segment:1`;
  const series=await call('research_polymarket_watch',{id:watch.id,action:'series',request_json:JSON.stringify({entity,evaluated_at:now})});
  const request={source:{watch_id:watch.id},features:[{id:'midpoint'},{id:'spread'}],split:now-6000,evaluated_at:now,target:{kind:'time_zones',entity,intervals:[{start:now-18000,end:now-17100}]},expected_source_sha256:series.source.sha256};
  await assert.rejects(()=>call('save_label_experiment',{product:'polymarket_watch',question:'changed source',request_json:JSON.stringify({...request,expected_source_sha256:'0'.repeat(64)})}),/source|fingerprint|changed/i);
  const saved=await call('save_label_experiment',{product:'polymarket_watch',question:'Marked watch zone',request_json:JSON.stringify(request)});
  assert.equal(saved.result.target.entity,entity);assert.ok(saved.result.train.marked_outcomes.samples>0);
  const replay=await call('replay_label_experiment',{id:saved.id});assert.equal(replay.results_match,true);assert.equal(replay.engine_match,true);
 }finally{jobs?.close();rmSync(dir,{recursive:true,force:true})}
});
