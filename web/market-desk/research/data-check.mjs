import {checkData,featureKey,prepare} from './common-engine.mjs';

// Joint completeness is evaluated on the same point-in-time transformed rows as research.
export function checkResearchData(dataset,features,evaluatedAt){
 const result=checkData(dataset,features,evaluatedAt),prepared=prepare(dataset,features,evaluatedAt),keys=features.map(featureKey);
 const reasons={missing_time:0,future_time:0,missing_entity:0,missing_outcome:0,invalid_outcome_timing:0,pending_outcome:0};
 for(const row of dataset.rows){
  if(!Number.isFinite(row.at)){reasons.missing_time++;continue}
  if(row.at>evaluatedAt){reasons.future_time++;continue}
  if(!row.entity){reasons.missing_entity++;continue}
  const outcome=row.outcome;
  if(!Number.isFinite(outcome?.value)||!Number.isFinite(outcome?.end_at)||!Number.isFinite(outcome?.available_at))reasons.missing_outcome++;
  else if(outcome.end_at<=row.at||outcome.available_at<outcome.end_at)reasons.invalid_outcome_timing++;
  else if(outcome.available_at>evaluatedAt)reasons.pending_outcome++;
 }
 result.coverage.exclusion_reasons=reasons;
 const groups=new Map();for(const row of dataset.rows){if(!Number.isFinite(row.at)||row.at>evaluatedAt||!row.entity)continue;const key=JSON.stringify([row.entity,row.at]),group=groups.get(key)||{entity:row.entity,count:0};group.count++;groups.set(key,group)}
 const duplicates=[...groups.values()].filter(group=>group.count>1);
 result.coverage.duplicate_entity_timestamps={groups:duplicates.length,observations:duplicates.reduce((sum,group)=>sum+group.count,0),excess_observations:duplicates.reduce((sum,group)=>sum+group.count-1,0),entities:new Set(duplicates.map(group=>group.entity)).size};
 result.coverage.duplicate_note='Duplicate entity timestamps are not excluded from the existing calculations; they can affect sample counts and rolling features.';

 if(dataset.product==='ironflow_hip4'&&dataset.provenance?.source_schema==='ironflow-hyperliquid-outcomes/fills'){
  const byEntity=new Map();for(const group of groups.values()){let times=byEntity.get(group.entity);if(!times){times=[];byEntity.set(group.entity,times)}}
  for(const [key,group] of groups){const [,at]=JSON.parse(key);byEntity.get(group.entity).push(at)}
  let unique=0,gaps=0,missing=0,irregular=0,longest=null;
  for(const times of byEntity.values()){times.sort((a,b)=>a-b);unique+=times.length;for(let i=1;i<times.length;i++){const a=times[i-1],b=times[i],delta=b-a;longest=longest===null?delta:Math.max(longest,delta);if(!Number.isSafeInteger(a)||!Number.isSafeInteger(b)||a%60!==0||b%60!==0){irregular++;continue}if(delta>60){gaps++;missing+=delta/60-1}}}
  result.coverage.continuity={cadence_seconds:60,unique_times:unique,gap_intervals:gaps,minutes_without_bucket:missing,irregular_intervals:irregular,longest_interval_seconds:longest,note:'Minute-end trade buckets only: a missing bucket does not establish an outage. Rolling transforms count available observations and may span these gaps; calculations are unchanged.'};
  const rolling=features.filter(s=>(s.transform||'identity')!=='identity');
  result.coverage.rolling_window_spans=duplicates.length?null:rolling.map(spec=>{
   const needed=spec.window+(['delta','rsi'].includes(spec.transform)?1:0),nominal=(needed-1)*60,byAsset=new Map();
   for(const row of dataset.rows){if(!Number.isFinite(row.at)||row.at>evaluatedAt||!row.entity)continue;const fact=row.facts?.[spec.id];if(!Number.isFinite(fact?.value)||!Number.isFinite(fact?.available_at)||fact.available_at>row.at||!fact.source)continue;let times=byAsset.get(row.entity);if(!times){times=[];byAsset.set(row.entity,times)}times.push(row.at)}
   let complete=0,stretched=0,longest=null;for(const times of byAsset.values()){times.sort((a,b)=>a-b);for(let i=needed-1;i<times.length;i++){const elapsed=times[i]-times[i-needed+1];complete++;if(elapsed>nominal)stretched++;longest=longest===null?elapsed:Math.max(longest,elapsed)}}
   return {feature:featureKey(spec),transform:spec.transform,observations:needed,complete_windows:complete,nominal_seconds:nominal,stretched_windows:stretched,longest_seconds:longest};
  });
  result.coverage.rolling_window_note=duplicates.length?'Elapsed spans unavailable because duplicate entity timestamps affect rolling input history.':'Windows count eligible observations, not elapsed time. Elapsed spans use recorded timestamps; stretched windows exceed consecutive one-minute buckets. Missing or late facts are omitted as in the current engine; undefined transform values may still have complete input windows.';
 }

 const complete=row=>keys.every(key=>Number.isFinite(row.values[key]));
 const observations=prepared.observed.filter(complete),outcomes=prepared.rows.filter(complete);
 result.coverage.joint={feature_complete:observations.length,complete_with_outcomes:outcomes.length,first_at:observations[0]?.at??null,last_at:observations.at(-1)?.at??null};
 const impacts=keys.map(feature=>({feature,missing_observations:0,exclusive_loss_observations:0,exclusive_loss_mature_outcomes:0,first_available_at:null,last_available_at:null}));
 for(const row of prepared.observed){const absent=[];for(let i=0;i<keys.length;i++){const impact=impacts[i];if(Number.isFinite(row.values[keys[i]])){if(impact.first_available_at===null)impact.first_available_at=row.at;impact.last_available_at=row.at}else{impact.missing_observations++;absent.push(i)}}if(absent.length===1)impacts[absent[0]].exclusive_loss_observations++}
 for(const row of prepared.rows){const absent=[];for(let i=0;i<keys.length;i++)if(!Number.isFinite(row.values[keys[i]]))absent.push(i);if(absent.length===1)impacts[absent[0]].exclusive_loss_mature_outcomes++}
 result.coverage.feature_impact=impacts.sort((a,b)=>b.exclusive_loss_observations-a.exclusive_loss_observations||a.feature.localeCompare(b.feature));
 return result;
}
