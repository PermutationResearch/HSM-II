import {prepare} from './common-engine.mjs';
import {outcomeStats} from './label-stats.mjs';

// All cells in each window share one feature-complete baseline.
export function lookbackSensitivity(dataset,{feature_id,transform,windows,thresholds,op,split,evaluated_at,train_start=null,holdout_end=null,embargo_seconds=0}) {
 if(typeof feature_id!=='string'||!['delta','sma','percentile','zscore','stddev','rsi'].includes(transform)||!Array.isArray(windows)||windows.length<1||windows.length>8||new Set(windows).size!==windows.length||windows.some(w=>!Number.isSafeInteger(w)||w<(transform==='delta'?1:2)||w>730))throw Error('Provide one rolling feature and 1–8 distinct valid windows');
 if(!Array.isArray(thresholds)||!thresholds.length||thresholds.length>11||thresholds.some(x=>!Number.isFinite(x))||new Set(thresholds).size!==thresholds.length||!['>','<='].includes(op))throw Error('Provide 1–11 distinct finite thresholds and an operator');
 if(!Number.isFinite(split)||!Number.isFinite(evaluated_at)||split>=evaluated_at)throw Error('Invalid split');
 if(train_start!==null&&(!Number.isFinite(train_start)||train_start>=split))throw Error('Invalid training start');
 if(holdout_end!==null&&(!Number.isFinite(holdout_end)||holdout_end<=split||holdout_end>evaluated_at))throw Error('Invalid holdout end');
 if(!Number.isSafeInteger(embargo_seconds)||embargo_seconds<0||!Number.isFinite(split-embargo_seconds))throw Error('Invalid embargo');
 const specs=windows.map((window,i)=>({id:feature_id,transform,window,key:`lookback_${i}`})),prepared=prepare(dataset,specs,evaluated_at);
 const build=rows=>{const complete=rows.filter(row=>specs.every(spec=>Number.isFinite(row.values[spec.key])));return {eligible:complete.length,excluded_incomplete:rows.length-complete.length,baseline:outcomeStats(complete),cells:specs.map(spec=>thresholds.map(threshold=>{const selected=complete.filter(row=>op==='>'?row.values[spec.key]>threshold:row.values[spec.key]<=threshold);return {...outcomeStats(selected),eligible:complete.length,coverage:complete.length?selected.length/complete.length:null};}))};};
 const train=prepared.rows.filter(row=>(train_start===null||row.at>=train_start)&&row.at<split&&row.outcome_at<split-embargo_seconds),holdout=prepared.rows.filter(row=>row.at>=split&&(holdout_end===null||(row.at<holdout_end&&row.outcome_end<holdout_end)));
 return {schema:'research-lookback-sensitivity/v1',product:dataset.product,feature_id,feature_definition:dataset.features.find(f=>f.id===feature_id),transform,windows,thresholds,op,train_start,split,embargo_seconds,holdout_end,evaluated_at,train:build(train),holdout:build(holdout),coverage:prepared.coverage,outcome:dataset.outcome,costs:dataset.costs,provenance:dataset.provenance,note:'Windows count valid observations per entity, not elapsed time. All cells in each split share a feature-complete baseline; outcomes may overlap. Thresholds are not selected and holdout inspection is exploratory, not independent forward performance.'};
}
