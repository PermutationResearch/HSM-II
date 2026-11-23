import {createHash} from 'node:crypto';
import {readFileSync} from 'node:fs';
import {readShadowHistory,shadowHistoryDataset} from './pinechart-shadow-history.mjs';
import {prepare,reviewForward} from './common-engine.mjs';

export function shadowMonitorEngine(){const hash=createHash('sha256');for(const file of ['common-engine.mjs','pinechart-shadow-history.mjs','pinechart-shadow-research.mjs'])hash.update(file).update('\0').update(readFileSync(new URL(file,import.meta.url))).update('\0');return {sha256:hash.digest('hex')};}
// Every review uses sampled local receipt times and preserves connection boundaries.
export async function monitorShadowRules(jobs,{shadowDir,now=Math.floor(Date.now()/1000)}) {
 const entries=jobs.listWorkspace('pinechart_shadow_history'),signals=[],cache=new Map();
 const sourceId=shadowDir?createHash('sha256').update(shadowDir).digest('hex'):null,engine=shadowMonitorEngine();
 for(const entry of entries){try{
  const record=entry.record,monitorFrom=entry.monitor_from??entry.frozen_at;
  if(!sourceId||record.source_id!==sourceId){signals.push({id:entry.id,name:entry.name,status:'source_changed'});continue}
  if(record.calculation_engine?.sha256!==engine.sha256){signals.push({id:entry.id,name:entry.name,status:'engine_changed'});continue}
  const coin=record.source?.coin;if(typeof coin!=='string'||!/^#\d+$/.test(coin))throw Error('Exact shadow contract is required');
  if(!cache.has(coin))cache.set(coin,shadowHistoryDataset(await readShadowHistory(shadowDir,{coin})));
  const dataset=cache.get(coin);
  if(JSON.stringify(dataset.outcome)!==JSON.stringify(record.outcome)||JSON.stringify(dataset.costs)!==JSON.stringify(record.costs)){signals.push({id:entry.id,name:entry.name,status:'assumptions_changed'});continue}
  const result=reviewForward(dataset,{features:record.settings.features,rule:record.selection.rule,frozen_at:monitorFrom,evaluated_at:now});
  const prepared=prepare(dataset,record.settings.features,now),observed=prepared.observed.filter(row=>row.at>monitorFrom),sample=observed.at(-1),required=[...new Set(record.selection.rule.flatMap(condition=>[condition.id,condition.right_id].filter(Boolean)))];
  const missing=sample?required.filter(key=>!Number.isFinite(sample.values[key])):[];
  const input_sampling={last_sample:sample?{at:sample.at,eligible:missing.length===0,reasons:missing.map(key=>`Feature ${key} unavailable or warming up`)}:null};
  const matured=prepared.rows.filter(row=>row.at>monitorFrom),eligible=matured.filter(row=>required.every(key=>Number.isFinite(row.values[key]))).length;
  const forward={...result.forward,eligible,coverage:eligible?result.forward.samples/eligible:null,excluded_missing_features:matured.length-eligible};
  const events=jobs.recordWorkspaceObservations(entry.id,result.observation_states,result.latest),age=Number.isFinite(result.latest?.at)?now-result.latest.at:null;
  const freshness={status:age===null?'unknown':age>900?'stale':'fresh',age_seconds:age,threshold_seconds:900};
  signals.push({id:entry.id,name:entry.name,coin,rule:record.selection.rule,status:dataset.source_coverage.truncated?'truncated':input_sampling.last_sample?.eligible===false?'input_unavailable':freshness.status==='stale'?'observation_stale':freshness.status==='unknown'?'no_post_freeze_observations':'ok',observations:result.observations,latest:result.latest,forward,input_sampling,observation_freshness:freshness,source_coverage:dataset.source_coverage,events});
 }catch(error){signals.push({id:entry.id,name:entry.name,status:'error',error:String(error.message).slice(0,300)})}}
 const status=!entries.length?'no_saved_signals':signals.some(s=>['error','source_changed','engine_changed','assumptions_changed','truncated'].includes(s.status))?'partial':signals.some(s=>s.status==='input_unavailable')?'input_unavailable':signals.some(s=>s.status==='observation_stale')?'observation_stale':signals.some(s=>s.status==='no_post_freeze_observations')?'awaiting_observations':'ok';
 const report={product:'pinechart_shadow_history',status,checked_at:now,signals,note:'Post-freeze sampled public book midpoint changes, not fills, execution or paper profit. Forward counts use the currently retained bounded recording window; eligible outcomes require all rule inputs.'};
 if(JSON.stringify(report).length>1000000)throw Error('Shadow review exceeds 1 MB');
 jobs.recordMonitor('pinechart_shadow_history',status,report,null,now);return report;
}
