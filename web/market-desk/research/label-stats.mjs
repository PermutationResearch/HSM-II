import {prepare,featureKey} from './common-engine.mjs';

const finite=Number.isFinite;
const mean=values=>values.length?values.reduce((a,b)=>a+b,0)/values.length:null;
export function validateTimeZones(target,evaluatedAt,observed){
 if(!target||typeof target!=='object'||Array.isArray(target)||target.kind!=='time_zones'||Object.keys(target).some(key=>!['kind','entity','intervals'].includes(key))||typeof target.entity!=='string'||!target.entity||target.entity.length>300||!observed.some(row=>row.entity===target.entity))throw Error('A known exact entity is required for time zones');
 if(!Array.isArray(target.intervals)||!target.intervals.length||target.intervals.length>32||target.intervals.some((interval,i)=>!interval||typeof interval!=='object'||Array.isArray(interval)||Object.keys(interval).some(key=>!['start','end'].includes(key))||!Number.isSafeInteger(interval.start)||!Number.isSafeInteger(interval.end)||interval.start>=interval.end||interval.end>evaluatedAt||(i>0&&interval.start<target.intervals[i-1].end)))throw Error('Time zone intervals must be ordered, non-overlapping, bounded and end by evaluation');
}
export const matchesTimeZone=(target,row)=>target.intervals.some(interval=>row.at>=interval.start&&row.at<interval.end);
export function outcomeStats(rows){
 const values=rows.map(row=>row.outcome),sorted=[...values].sort((a,b)=>a-b),positive=values.filter(value=>value>0),n=values.length;
 const middle=Math.floor(n/2),median=!n?null:n%2?sorted[middle]:sorted[middle-1]/2+sorted[middle]/2;
 return {samples:n,eligible:n,coverage:n?1:null,mean:mean(values),median,positive_count:positive.length,positive_rate:n?positive.length/n:null,positive_mean:mean(positive)};
}
function labelTransitions(rows, matches, observed) {
 const entities=new Map(),eligible=new Map();for(const row of observed){const items=entities.get(row.entity)||[];items.push(row);entities.set(row.entity,items);}for(const row of rows){const key=JSON.stringify([row.entity,row.at]),items=eligible.get(key)||[];items.push(row);eligible.set(key,items);}
 let flips=0,pairs=0,ambiguous=0,positiveRun=0,negativeRun=0;
 for(const items of entities.values()){
  items.sort((a,b)=>a.at-b.at);let previous=null,run=0;
  for(let i=0;i<items.length;){
   let end=i+1;while(end<items.length&&items[end].at===items[i].at)end++;
   const selected=eligible.get(JSON.stringify([items[i].entity,items[i].at]))||[];
   if(end-i>1||selected.length>1){ambiguous+=selected.length;previous=null;run=0;i=end;continue;}
   if(!selected.length){previous=null;run=0;i=end;continue;}
   const value=matches(selected[0]);if(previous!==null){pairs++;if(value!==previous){flips++;run=0;}}
   run++;if(value)positiveRun=Math.max(positiveRun,run);else negativeRun=Math.max(negativeRun,run);
   previous=value;i=end;
  }
 }
 return {flips,adjacent_pairs:pairs,longest_positive_run_observations:positiveRun,longest_negative_run_observations:negativeRun,ambiguous_observations:ambiguous,definition:'Ordered eligible observations per entity; recorded exclusions and tied timestamps break sequences. Unrecorded samples and elapsed-time gaps are not measured.'};
}
export function labelStats(dataset,{features,split,evaluated_at,train_start=null,holdout_end=null,embargo_seconds=0,target={op:'>',threshold:0}}){
 const p=prepare(dataset,features,evaluated_at);
 const zones=target?.kind==='time_zones';
 if(!target||typeof target!=='object'||Array.isArray(target)||typeof dataset.outcome?.unit!=='string'||!dataset.outcome.unit||(!zones&&(!['>','<='].includes(target.op)||!finite(target.threshold)||Object.keys(target).some(key=>!['op','threshold'].includes(key)))))throw Error('Invalid classification target; provide an outcome threshold and > or <= operator');
 if(!finite(split)||split>=evaluated_at)throw Error('Invalid split');
 if(!Number.isSafeInteger(embargo_seconds)||embargo_seconds<0||!finite(split-embargo_seconds))throw Error('Invalid embargo');
 if(train_start!==null&&(!finite(train_start)||train_start>=split))throw Error('Invalid training start');
 if(holdout_end!==null&&(!finite(holdout_end)||holdout_end<=split||holdout_end>evaluated_at))throw Error('Invalid holdout end');
 if(zones)validateTimeZones(target,evaluated_at,p.observed);
 const scoped=zones?p.rows.filter(row=>row.entity===target.entity):p.rows;
 const train=scoped.filter(row=>(train_start===null||row.at>=train_start)&&row.at<split&&row.outcome_at<split-embargo_seconds),test=scoped.filter(row=>row.at>=split&&(holdout_end===null||(row.at<holdout_end&&row.outcome_end<holdout_end)));
 const complete=rows=>rows.filter(row=>features.every(feature=>finite(row.values[featureKey(feature)])));
 const matches=zones?row=>matchesTimeZone(target,row):row=>target.op==='>'?row.outcome>target.threshold:row.outcome<=target.threshold;
 const label=rows=>{const positive_count=rows.filter(matches).length;return {samples:rows.length,positive_count,positive_rate:rows.length?positive_count/rows.length:null,transitions:labelTransitions(rows,matches,p.observed)}};
 const summarize=rows=>{const eligible=complete(rows);return {all:outcomeStats(rows),feature_complete:outcomeStats(eligible),label_all:label(rows),label_feature_complete:label(eligible),...(zones?{marked_outcomes:outcomeStats(rows.filter(matches)),unmarked_outcomes:outcomeStats(rows.filter(row=>!matches(row)))}:{})}};
 return {schema:'research-label-stats/v1',product:dataset.product,features,train_start,split,holdout_end,embargo_seconds,evaluated_at,target:zones?target:{...target,unit:dataset.outcome.unit},train:summarize(train),holdout:summarize(test),outcome:dataset.outcome,costs:dataset.costs,coverage:p.coverage,provenance:dataset.provenance,note:zones?'Retrospective manually specified time zones, scoped to the named entity; intervals include start and exclude end. Rates and outcome comparisons use only observations with mature outcomes. Labels may use hindsight and are not independent forward signals or portfolio performance.':'Target rates describe the specified outcome threshold. Outcome positive means greater than zero. Positive-only mean is an optimistic per-observation selection, not a portfolio return or achievable perfect-foresight strategy.'};
}
