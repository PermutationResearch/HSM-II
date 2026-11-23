import {prepare} from './common-engine.mjs';

const note='Feature-complete baseline uses all mature outcomes in the same validation fold with the rule inputs available. The selected mean and positive rate are observation-level, not independent forward or portfolio performance.';
const stats=values=>({samples:values.length,mean:values.length?values.reduce((sum,value)=>sum+value,0)/values.length:null,positive_rate:values.length?values.filter(value=>value>0).length/values.length:null});
function preparedRows(dataset,result){
 if(result?.schema!=='research-optimization/v1'||!Array.isArray(result.candidates)||!Array.isArray(result.settings?.features)||!Number.isFinite(result.settings.evaluated_at))throw Error('A saved threshold search is required');
 return prepare(dataset,result.settings.features,result.settings.evaluated_at).rows;
}
function evaluateFold(rows,fold){
 if(!Number.isFinite(fold?.start)||!Number.isFinite(fold?.end)||fold.start>=fold.end||!Array.isArray(fold.rule)||!fold.rule.length||fold.rule.some(c=>typeof c.id!=='string'||!['>','<='].includes(c.op)||!Number.isFinite(c.value)))throw Error('Saved fold rule is invalid');
 const complete=rows.filter(row=>row.at>=fold.start&&row.at<fold.end&&row.outcome_at<fold.end&&fold.rule.every(c=>Number.isFinite(row.values[c.id])));
 const matches=row=>fold.rule.every(c=>c.op==='>'?row.values[c.id]>c.value:row.values[c.id]<=c.value);
 const matching=complete.filter(matches),baseline=stats(complete.map(row=>row.outcome)),selected=stats(matching.map(row=>row.outcome));
 if(selected.samples!==fold.validation?.samples||selected.mean!==fold.validation?.mean||selected.positive_rate!==fold.validation?.positive_rate)throw Error('Saved fold results do not match the retained dataset');
 return {complete,matches,baseline,selected};
}

// Recompute comparisons on the same eligible outcomes and feature subset as each fold rule.
export function thresholdFoldEvidence(dataset,result){
 const prepared=preparedRows(dataset,result),rows=[];
 for(const [index,candidate] of result.candidates.entries()){
  if(!Array.isArray(candidate.folds))throw Error('Fold rules are unavailable in this saved experiment');
  for(const fold of candidate.folds){const {selected,baseline}=evaluateFold(prepared,fold);rows.push({rank:index+1,start:fold.start,end:fold.end,rule:fold.rule,selected,baseline});}
 }
 return {schema:'research-threshold-fold-evidence/v1',product:dataset.product,rows,outcome:dataset.outcome,costs:dataset.costs,provenance:dataset.provenance,note};
}

// Return exactly the feature-complete observations used by one saved validation fold.
export function thresholdFoldObservations(dataset,result,{rank,fold_index,offset=0,limit=25}){
 if(!Number.isSafeInteger(rank)||rank<1||!Number.isSafeInteger(fold_index)||fold_index<0||!Number.isSafeInteger(offset)||offset<0||!Number.isSafeInteger(limit)||limit<1||limit>50)throw Error('Invalid fold or pagination');
 const prepared=preparedRows(dataset,result),fold=result.candidates[rank-1]?.folds?.[fold_index];
 if(!fold)throw Error('Saved fold not found');
 const {complete,matches,selected}=evaluateFold(prepared,fold);
 return {schema:'research-threshold-fold-observations/v1',product:dataset.product,rank,fold_index,start:fold.start,end:fold.end,rule:fold.rule,total:complete.length,total_selected:selected.samples,offset,limit,rows:complete.slice(offset,offset+limit).map(row=>({entity:row.entity,at:row.at,inputs:Object.fromEntries(fold.rule.map(c=>[c.id,row.values[c.id]])),matched:matches(row),outcome:row.outcome,outcome_end:row.outcome_end,outcome_available_at:row.outcome_at})),outcome:dataset.outcome,costs:dataset.costs,provenance:dataset.provenance,note};
}
