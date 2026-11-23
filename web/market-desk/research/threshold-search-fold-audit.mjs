import {prepare,featureKey} from './common-engine.mjs';
import {auditThresholdSearch} from './threshold-search-audit.mjs';

const average=values=>values.length?values.reduce((a,b)=>a+b,0)/values.length:null;
function stats(rows,rule){
 const values=rows.filter(row=>rule.every(c=>Number.isFinite(row.values[c.id])&&Number.isFinite(c.value)&&(c.op==='>'?row.values[c.id]>c.value:row.values[c.id]<=c.value))).map(row=>row.outcome),positive=values.filter(value=>value>0),sorted=[...values].sort((a,b)=>a-b),middle=Math.floor(sorted.length/2);
 return {samples:values.length,eligible:rows.length,coverage:rows.length?values.length/rows.length:null,mean:average(values),median:!sorted.length?null:sorted.length%2?sorted[middle]:sorted[middle-1]/2+sorted[middle]/2,positive_count:positive.length,positive_rate:values.length?positive.length/values.length:null,positive_mean:average(positive)};
}
export function auditThresholdFolds(dataset,result){
 const audit=auditThresholdSearch(result),settings=result.settings,{features,folds,holdout_start,evaluated_at,min_samples}=settings,train_start=settings.train_start??null,embargo=settings.embargo_seconds??0;
 if(!Array.isArray(folds)||!folds.length||folds.length>10||!Number.isSafeInteger(min_samples)||min_samples<1||!Number.isFinite(holdout_start)||!Number.isFinite(evaluated_at)||!Number.isSafeInteger(embargo)||embargo<0)throw Error('Invalid saved fold settings');
 const rows=prepare(dataset,features,evaluated_at).rows;
 const foldInputs=folds.map(fold=>{const train=rows.filter(row=>(train_start===null||row.at>=train_start)&&row.at<fold.start&&row.outcome_at<fold.start-embargo),validation=rows.filter(row=>row.at>=fold.start&&row.at<fold.end&&row.outcome_at<fold.end),sorted=new Map(features.map(feature=>{const key=featureKey(feature);return [key,train.map(row=>row.values[key]).filter(Number.isFinite).sort((a,b)=>a-b)];}));return {fold,train,validation,sorted};});
 const draws=audit.draws.map(draw=>{
  const foldResults=foldInputs.map(({fold,train,validation,sorted})=>{const rule=draw.spec.map(c=>{const values=sorted.get(c.id);return {id:c.id,op:c.op,value:values.length?values[Math.floor((values.length-1)*c.q)]:null};});return {start:fold.start,end:fold.end,rule,validation:train.length>=min_samples&&rule.every(c=>Number.isFinite(c.value))?stats(validation,rule):{samples:0,mean:null,positive_rate:null}};});
  const eligible=foldResults.every(fold=>fold.validation.samples>=min_samples);return {...draw,folds:foldResults,eligible,fold_mean:eligible?average(foldResults.map(fold=>fold.validation.mean)):null,rank:null};
 });
 const ranked=draws.filter(draw=>draw.eligible).sort((a,b)=>b.fold_mean-a.fold_mean);if(ranked.length!==result.eligible_candidates)throw Error('Reconstructed eligible count differs from saved search');
 ranked.forEach((draw,index)=>{draw.rank=index+1;});
 for(const [index,candidate] of result.candidates.entries()){const reconstructed=ranked[index];if(!reconstructed||JSON.stringify(reconstructed.spec)!==JSON.stringify(candidate.search_spec)||JSON.stringify(reconstructed.folds)!==JSON.stringify(candidate.folds)||reconstructed.fold_mean!==candidate.fold_mean)throw Error('Reconstructed fold results differ from saved ranks');}
 return {...audit,draws,note:'Reconstructed validation-fold results from the retained snapshot, verified against the saved ranked candidates and eligible count. Ranks are validation selection, not independent forward or holdout performance. Duplicate counts are not a statistical significance or multiple-testing correction.'};
}
