import { featureKey, prepare } from './common-engine.mjs';

const finite=Number.isFinite;
function sampledPoints(rows,key) {
 const count=Math.min(rows.length,50),selected=Array.from({length:count},(_,i)=>rows[count===1?0:Math.floor(i*(rows.length-1)/(count-1))]);
 return {total:rows.length,returned:count,truncated:count<rows.length,method:'evenly spaced in observation order',rows:selected.map(row=>({entity:row.entity,at:row.at,x:row.values[key],y:row.outcome}))};
}
function summarize(rows,key,line=null) {
 const n=rows.length;if(!n)return {samples:0,slope:null,intercept:null,correlation:null,mse:null};
 const x=rows.reduce((sum,row)=>sum+row.values[key]/n,0),y=rows.reduce((sum,row)=>sum+row.outcome/n,0);
 let xx=0,yy=0,xy=0;for(const row of rows){const dx=row.values[key]-x,dy=row.outcome-y;xx+=dx*dx;yy+=dy*dy;xy+=dx*dy;}
 const slope=n>=2&&xx>0?xy/xx:null,intercept=finite(slope)?y-slope*x:null,correlation=n>=2&&xx>0&&yy>0?xy/Math.sqrt(xx*yy):null;
 const mse=line&&finite(line.slope)&&finite(line.intercept)?rows.reduce((sum,row)=>sum+(row.outcome-(line.intercept+line.slope*row.values[key]))**2/n,0):null;
 return {samples:n,slope:finite(slope)?slope:null,intercept:finite(intercept)?intercept:null,correlation:finite(correlation)?Math.max(-1,Math.min(1,correlation)):null,mse:finite(mse)?mse:null};
}
function relationshipRows(dataset,{feature,split,evaluated_at,train_start=null,holdout_end=null,embargo_seconds=0}) {
 if(!feature||typeof feature!=='object'||Array.isArray(feature))throw Error('Provide one feature specification');
 if(!finite(split)||!finite(evaluated_at)||split>=evaluated_at)throw Error('Invalid split');
 if(train_start!==null&&(!finite(train_start)||train_start>=split))throw Error('Invalid training start');
 if(holdout_end!==null&&(!finite(holdout_end)||holdout_end<=split||holdout_end>evaluated_at))throw Error('Invalid holdout end');
 if(!Number.isSafeInteger(embargo_seconds)||embargo_seconds<0)throw Error('Invalid embargo');
 const p=prepare(dataset,[feature],evaluated_at),key=featureKey(feature),complete=p.rows.filter(row=>finite(row.values[key]));
 const train=complete.filter(row=>(train_start===null||row.at>=train_start)&&row.at<split&&row.outcome_at<split-embargo_seconds);
 const holdout=complete.filter(row=>row.at>=split&&(holdout_end===null||(row.at<holdout_end&&row.outcome_end<holdout_end)));
 return {p,key,train,holdout};
}
export function relationshipObservations(dataset,request,{window,offset=0,limit=25}) {
 if(!['train','holdout'].includes(window)||!Number.isSafeInteger(offset)||offset<0||!Number.isSafeInteger(limit)||limit<1||limit>50)throw Error('Provide train or holdout, nonnegative offset and limit 1–50');
 const {key,train,holdout}=relationshipRows(dataset,request),rows=window==='train'?train:holdout;
 return {schema:'research-relationship-observations/v1',window,total:rows.length,offset,limit,rows:rows.slice(offset,offset+limit).map(row=>({entity:row.entity,at:row.at,x:row.values[key],y:row.outcome})),feature:request.feature,outcome:dataset.outcome,costs:dataset.costs,provenance:dataset.provenance,note:'Recorded feature-complete pairs; not independent forward evidence or portfolio performance.'};
}
export function featureRelationship(dataset,{feature,split,evaluated_at,train_start=null,holdout_end=null,embargo_seconds=0}) {
 const {p,key,train,holdout}=relationshipRows(dataset,{feature,split,evaluated_at,train_start,holdout_end,embargo_seconds});
 const fitted=summarize(train,key);
 return {schema:'research-feature-relationship/v1',product:dataset.product,feature,feature_definition:dataset.features.find(item=>item.id===feature.id),split,train_start,holdout_end,embargo_seconds,evaluated_at,train:fitted,holdout:summarize(holdout,key,fitted),points:{train:sampledPoints(train,key),holdout:sampledPoints(holdout,key)},coverage:p.coverage,outcome:dataset.outcome,costs:dataset.costs,provenance:dataset.provenance,note:'Descriptive linear association, not causality or portfolio performance. Holdout MSE uses the training fit; holdout slope and correlation are descriptive and can consume the holdout. Observations may overlap.'};
}
