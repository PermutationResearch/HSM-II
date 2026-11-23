import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync,rmSync} from 'node:fs';
import {join} from 'node:path';
import {tmpdir} from 'node:os';
import {createResearchJobs} from '../research-jobs.mjs';
import {polymarketWatchDataset} from '../research/polymarket-watch-research.mjs';
import {monitorPolymarketRules,polymarketRuleEngine,polymarketWatchIdentity} from '../research/polymarket-rule-monitor.mjs';

test('a sliding watch window does not create a false firing transition',async()=>{
 const dir=mkdtempSync(join(tmpdir(),'poly-window-')),oldNow=Date.now;let jobs;
 try{
  const watch={id:'fixture-watch',token_id:'123',frozen_at:100,active:true},book=(at,mid)=>({observed_at:at,best_bid:mid===null?null:mid-.01,best_ask:mid===null?null:mid+.01,midpoint:mid,source:'synthetic fixture'});
  let data={watch,truncated:false,samples:[book(200,.6),book(400,null),book(600,.6),book(700,.6)]};
  Date.now=()=>900000;jobs=createResearchJobs({dbPath:join(dir,'catalog.sqlite'),storePath:join(dir,'unused')});const dataset=polymarketWatchDataset(data,900);
  const signal=jobs.saveWorkspace({product:'polymarket_watch',name:'Fixture',record:{source:{watch_id:watch.id},source_id:polymarketWatchIdentity(watch),calculation_engine:polymarketRuleEngine(),outcome:dataset.outcome,costs:dataset.costs,settings:{features:[{id:'midpoint'}]},selection:{rule:[{id:'midpoint',op:'>',value:.5}]}}});
  // Freeze before the two monitored samples, while retaining the real catalog and event store.
  const {DatabaseSync}=await import('node:sqlite');const db=new DatabaseSync(join(dir,'catalog.sqlite'));db.prepare('UPDATE workspace_catalog SET frozen_at=? WHERE id=?').run(500,signal.id);db.close();
  const proxy={...jobs,polymarketWatchReviewData:()=>data};const first=monitorPolymarketRules(proxy,{now:900}).signals[0];assert.equal(first.events.length,1);assert.equal(first.events[0].at,600);
  const legacy=new DatabaseSync(join(dir,'catalog.sqlite'));legacy.prepare('UPDATE workspace_signal_state SET entity=? WHERE catalog_id=?').run('123:watch:fixture-watch:segment:2',signal.id);legacy.prepare('UPDATE workspace_signal_events SET entity=? WHERE catalog_id=?').run('123:watch:fixture-watch:segment:2',signal.id);legacy.close();
  data={watch,truncated:true,samples:[book(600,.6),book(700,.6),book(800,.6)]};const second=monitorPolymarketRules(proxy,{now:900}).signals[0];assert.equal(second.status,'truncated');assert.equal(second.events.length,1,'the same firing state is not re-added when the old segment disappears');
  data.samples.push(book(850,.4));const third=monitorPolymarketRules(proxy,{now:900}).signals[0];assert.equal(third.events.length,2,'a real state change still produces an event');assert.equal(third.events.at(-1).at,850);assert.equal(third.events.at(-1).firing,false);
 }finally{Date.now=oldNow;await jobs?.close();rmSync(dir,{recursive:true,force:true})}
});

test('saved rule does not infer a transition across a missing book',async()=>{
 const dir=mkdtempSync(join(tmpdir(),'poly-rule-gap-')),oldNow=Date.now;let jobs;
 try{
  const watch={id:'gap-watch',token_id:'123',frozen_at:100,active:true},book=(at,mid)=>({observed_at:at,best_bid:mid===null?null:mid-.01,best_ask:mid===null?null:mid+.01,midpoint:mid,source:'fixture'});
  let data={watch,truncated:false,samples:[book(600,.6),book(700,null),book(800,.4)]};
  Date.now=()=>900000;jobs=createResearchJobs({dbPath:join(dir,'catalog.sqlite'),storePath:join(dir,'unused')});const dataset=polymarketWatchDataset(data,900);
  const signal=jobs.saveWorkspace({product:'polymarket_watch',name:'Gap rule',record:{source:{watch_id:watch.id},source_id:polymarketWatchIdentity(watch),calculation_engine:polymarketRuleEngine(),outcome:dataset.outcome,costs:dataset.costs,settings:{features:[{id:'midpoint'}]},selection:{rule:[{id:'midpoint',op:'>',value:.5}]}}});
  const {DatabaseSync}=await import('node:sqlite');const db=new DatabaseSync(join(dir,'catalog.sqlite'));db.prepare('UPDATE workspace_catalog SET frozen_at=? WHERE id=?').run(500,signal.id);db.close();
  const proxy={...jobs,polymarketWatchReviewData:()=>data};let result=monitorPolymarketRules(proxy,{now:900}).signals[0];
  assert.deepEqual(result.events.map(e=>e.at),[600],'a changed state after a failed sample is not a witnessed transition');
  data.samples.push(book(850,.6));result=monitorPolymarketRules(proxy,{now:900}).signals[0];
  assert.deepEqual(result.events.map(e=>e.at),[600,850],'a later continuous change is recorded');
  const legacy=new DatabaseSync(join(dir,'catalog.sqlite'));legacy.prepare('INSERT INTO workspace_signal_events(catalog_id,entity,at,firing) VALUES(?,?,?,?)').run(signal.id,'watch:gap-watch',800,0);legacy.close();
  result=monitorPolymarketRules(proxy,{now:900}).signals[0];
  assert.deepEqual(result.events.map(e=>[e.at,e.evidence_status]),[[600,'initial_observation'],[800,'unverified'],[850,'observed_change']]);
  data={...data,truncated:true,samples:data.samples.filter(s=>s.observed_at>=800)};
  result=monitorPolymarketRules(proxy,{now:900}).signals[0];
  assert.equal(result.events.find(e=>e.at===600).evidence_status,'unverified','events outside retained history cannot be reverified');
  assert.equal(result.events.find(e=>e.at===800).evidence_status,'unverified','a truncated window cannot prove an initial observation');
 }finally{Date.now=oldNow;await jobs?.close();rmSync(dir,{recursive:true,force:true})}
});
