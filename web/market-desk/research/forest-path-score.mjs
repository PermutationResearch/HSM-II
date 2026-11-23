import {prepare,featureKey} from './common-engine.mjs';
import {validateTimeZones,matchesTimeZone} from './label-stats.mjs';

// Use the same complete-case population and split semantics as forest training.
export function prepareForestPathScorer(dataset,settings) {
  if(!settings || !Array.isArray(settings.features) || !Number.isFinite(settings.holdout_start) || !Number.isFinite(settings.evaluated_at) || settings.holdout_start>=settings.evaluated_at) throw new Error('Saved forest settings are incomplete');
  const {train_start=null,holdout_end=null,embargo_seconds=0}=settings;
  if(train_start!==null&&(!Number.isFinite(train_start)||train_start>=settings.holdout_start))throw new Error('Invalid training start');
  if(holdout_end!==null&&(!Number.isFinite(holdout_end)||holdout_end<=settings.holdout_start||holdout_end>settings.evaluated_at))throw new Error('Invalid holdout end');
  if(!Number.isSafeInteger(embargo_seconds)||embargo_seconds<0||!Number.isFinite(settings.holdout_start-embargo_seconds))throw new Error('Invalid embargo');
  const keys=settings.features.map(featureKey), allowed=new Set(keys);
  const target=settings.task==='classification'?settings.target:null;
  const zones=target?.kind==='time_zones';
  if(target&&!zones&&(!['>','<='].includes(target.op)||!Number.isFinite(target.threshold))) throw new Error('Saved classification target is invalid');
  const prepared=prepare(dataset,settings.features,settings.evaluated_at);
  if(zones)validateTimeZones(target,settings.evaluated_at,prepared.observed);
  const complete=prepared.rows.filter(row=>(!zones||row.entity===target.entity)&&keys.every(key=>Number.isFinite(row.values[key])));
  const train=complete.filter(row=>(train_start===null||row.at>=train_start)&&row.at<settings.holdout_start&&row.outcome_at<settings.holdout_start-embargo_seconds),holdout=complete.filter(row=>row.at>=settings.holdout_start&&(holdout_end===null||(row.at<holdout_end&&row.outcome_end<holdout_end)));
  const summarize=rows=>{const sum=rows.reduce((a,row)=>a+row.outcome,0);const positive=target?rows.filter(row=>zones?matchesTimeZone(target,row):target.op==='>'?row.outcome>target.threshold:row.outcome<=target.threshold).length:null;return {samples:rows.length,mean_outcome:rows.length?sum/rows.length:null,positive_count:positive,positive_rate:target&&rows.length?positive/rows.length:null}};
  const baseline={train:summarize(train),holdout:summarize(holdout)};
  return {train,score(rule) {
    if(!Array.isArray(rule)||!rule.length||rule.length>4||rule.some(c=>!allowed.has(c.id)||!['>','<='].includes(c.op)||!Number.isFinite(c.value))) throw new Error('Saved forest path is invalid');
    const matches=row=>rule.every(c=>c.op==='>'?row.values[c.id]>c.value:row.values[c.id]<=c.value);
    return {schema:'research-forest-path-score/v1',product:dataset.product,rule,settings:{features:settings.features,holdout_start:settings.holdout_start,evaluated_at:settings.evaluated_at,target,train_start,holdout_end,embargo_seconds},train:summarize(train.filter(matches)),holdout:summarize(holdout.filter(matches)),baseline,outcome:dataset.outcome,costs:dataset.costs,coverage:prepared.coverage,provenance:dataset.provenance,note:(zones?'Retrospective time-zone labels may use hindsight. ':'')+'A bootstrap tree path, not the forest prediction or a portfolio return. Selection and holdout scores are exploratory; choosing this rule after examining holdout results requires a fresh independent test.'};
  }};
}

export function scoreForestPath(dataset,settings,rule) { return prepareForestPathScorer(dataset,settings).score(rule); }
