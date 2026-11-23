import {prepare} from './common-engine.mjs';

// A transparent fixed starter experiment, not a tuned strategy.
export function planPolymarketWatchForest(dataset,evaluatedAt) {
 const features=[{id:'midpoint'},{id:'spread'}],prepared=prepare(dataset,features,evaluatedAt);
 const rows=prepared.rows.filter(row=>Number.isFinite(row.values.midpoint)&&Number.isFinite(row.values.spread)).sort((a,b)=>a.at-b.at);
 const base={features,target:{op:'>',threshold:0},evaluated_at:evaluatedAt,seed:1,trees:8,min_samples:8,explain_samples:4};
 if(rows.length<40)return {status:'insufficient_data',complete_outcomes:rows.length,minimum_complete_outcomes:40,plan:null,reason:'At least 40 complete adjacent midpoint outcomes are required before proposing chronological windows.'};
 const start=rows[Math.floor(rows.length*.5)].at,holdout=rows[Math.floor(rows.length*.8)].at;
 const train=rows.filter(row=>row.at<start&&row.outcome_at<start).length,validation=rows.filter(row=>row.at>=start&&row.at<holdout&&row.outcome_at<holdout).length,test=rows.filter(row=>row.at>=holdout).length;
 if(start>=holdout||holdout>=evaluatedAt||Math.min(train,validation,test)<8)return {status:'insufficient_data',complete_outcomes:rows.length,minimum_complete_outcomes:40,window_counts:{train,validation,holdout:test},plan:null,reason:'The chronological windows do not each contain eight complete outcomes after split-crossing outcomes are excluded.'};
 return {status:'ready',complete_outcomes:rows.length,minimum_complete_outcomes:40,window_counts:{train,validation,holdout:test},plan:{...base,folds:[{start,end:holdout}],holdout_start:holdout}};
}
