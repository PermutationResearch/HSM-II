import {createHash} from 'node:crypto';
import {readFileSync} from 'node:fs';
import {polymarketWatchDataset} from './polymarket-watch-research.mjs';
import {prepare,reviewForward} from './common-engine.mjs';

export function polymarketRuleEngine(){const hash=createHash('sha256');for(const file of ['common-engine.mjs','polymarket-watch-research.mjs'])hash.update(file).update('\0').update(readFileSync(new URL(file,import.meta.url))).update('\0');return {sha256:hash.digest('hex')};}
export function polymarketWatchIdentity(watch){return createHash('sha256').update(JSON.stringify([watch.id,watch.token_id,watch.frozen_at])).digest('hex');}

export function monitorPolymarketRules(jobs,{now=Math.floor(Date.now()/1000)}={}){
 const entries=jobs.listWorkspace('polymarket_watch'),signals=[],cache=new Map(),engine=polymarketRuleEngine();
 for(const entry of entries){try{
  const record=entry.record,id=record.source?.watch_id;if(typeof id!=='string'||!id)throw Error('Saved watch ID is required');
  if(record.calculation_engine?.sha256!==engine.sha256){signals.push({id:entry.id,name:entry.name,status:'engine_changed'});continue}
  if(!cache.has(id)){const data=jobs.polymarketWatchReviewData(id,now);cache.set(id,{data,dataset:polymarketWatchDataset(data,now)});}
  const {data,dataset}=cache.get(id);if(record.source_id!==polymarketWatchIdentity(data.watch)){signals.push({id:entry.id,name:entry.name,status:'source_changed'});continue}
  if(JSON.stringify(dataset.outcome)!==JSON.stringify(record.outcome)||JSON.stringify(dataset.costs)!==JSON.stringify(record.costs)){signals.push({id:entry.id,name:entry.name,status:'assumptions_changed'});continue}
  const monitorFrom=entry.monitor_from??entry.frozen_at,result=reviewForward(dataset,{features:record.settings.features,rule:record.selection.rule,frozen_at:monitorFrom,evaluated_at:now});
  const prepared=prepare(dataset,record.settings.features,now),observed=prepared.observed.filter(row=>row.at>monitorFrom),latest=observed.at(-1),required=[...new Set(record.selection.rule.flatMap(c=>[c.id,c.right_id].filter(Boolean)))],missing=latest?required.filter(key=>!Number.isFinite(latest.values[key])):[];
  const matured=prepared.rows.filter(row=>row.at>monitorFrom),eligible=matured.filter(row=>required.every(key=>Number.isFinite(row.values[key]))).length;
  const forward={...result.forward,eligible,coverage:eligible?result.forward.samples/eligible:null,excluded_missing_features:matured.length-eligible,unit:dataset.outcome.unit};
  // Segment identities are local to the retained calculation window. Persist one
  // transition stream for the watch so dropping an old segment cannot invent a change.
  const segmentStarts=new Map();for(const row of dataset.rows)if(!segmentStarts.has(row.entity))segmentStarts.set(row.entity,row.at);
  const states=result.observation_states.map(state=>({...state,continuous_since:segmentStarts.get(state.entity)??null,entity:`watch:${id}`}));
  const storedEvents=jobs.recordWorkspaceObservations(entry.id,states,result.latest,{legacyPrefix:`${data.watch.token_id}:watch:${id}:segment:`,entity:`watch:${id}`});
  const stateIndex=new Map(states.map((state,index)=>[state.at,index]));
  const events=storedEvents.map(event=>{const index=stateIndex.get(event.at),state=states[index],previous=states[index-1];let evidence_status='unverified';
   if(state&&state.firing===event.firing){if(index===0&&!data.truncated)evidence_status='initial_observation';else if(previous&&Number.isSafeInteger(state.continuous_since)&&previous.at>=state.continuous_since&&state.at-previous.at<=900&&previous.firing!==state.firing)evidence_status='observed_change';}
   return {...event,evidence_status};});
  const attempt=data.samples.at(-1),age=latest?now-latest.at:null,unavailable=attempt&&attempt.observed_at>monitorFrom&&(!latest||attempt.observed_at>latest.at);
  const status=!data.watch.active?'watch_retired':data.truncated?'truncated':unavailable||missing.length?'input_unavailable':age===null?'no_post_freeze_observations':age>900?'observation_stale':'ok';
  signals.push({id:entry.id,name:entry.name,watch_id:id,token_id:data.watch.token_id,rule:record.selection.rule,features:record.settings.features,status,observations:result.observations,latest:result.latest,forward,input_sampling:{last_attempt_at:attempt?.observed_at??null,missing_features:missing},observation_freshness:{status:age===null?'unknown':age>900?'stale':'fresh',age_seconds:age,threshold_seconds:900},source_coverage:dataset.source_coverage,events});
 }catch(error){signals.push({id:entry.id,name:entry.name,status:'error',error:String(error.message).slice(0,300)})}}
 const status=!entries.length?'no_saved_signals':signals.some(s=>['error','source_changed','engine_changed','assumptions_changed','truncated','watch_retired'].includes(s.status))?'partial':signals.some(s=>s.status==='input_unavailable')?'input_unavailable':signals.some(s=>s.status==='observation_stale')?'observation_stale':signals.some(s=>s.status==='no_post_freeze_observations')?'awaiting_observations':'ok';
 const report={product:'polymarket_watch_rules',status,checked_at:now,signals,note:'Post-freeze locally observed book midpoint changes, not fills, trading returns or paper P&L; execution costs are not modeled. Gaps reset rolling features. Event evidence_status is recomputed from retained observations; unverified events are preserved but are not established transitions. Reviews use at most the latest 10,000 samples; truncated forward statistics omit older observations.'};
 if(JSON.stringify(report).length>1000000)throw Error('Polymarket rule review exceeds 1 MB');jobs.recordMonitor('polymarket_watch_rules',status,report,null,now);return report;
}
