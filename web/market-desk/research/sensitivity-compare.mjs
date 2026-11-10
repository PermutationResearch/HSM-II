import {prepare,sensitivity} from './common-engine.mjs';
import {outcomeStats} from './label-stats.mjs';

// Fixed thresholds are evaluated on the same holdout; no threshold is selected.
export function compareSensitivity(dataset,request){
 const {features,axes,split,evaluated_at,holdout_end=null}=request;
 const training=sensitivity(dataset,request);
 if(holdout_end!==null&&(!Number.isFinite(holdout_end)||holdout_end<=split||holdout_end>evaluated_at))throw Error('Invalid holdout end');
 const holdout=prepare(dataset,features,evaluated_at).rows.filter(row=>row.at>=split&&(holdout_end===null||(row.at<holdout_end&&row.outcome_end<holdout_end)));
 const holdout_cells=training.cells.map(row=>row.map(cell=>{
  const selected=holdout.filter(item=>cell.rule.every(condition=>Number.isFinite(item.values[condition.id])&&(condition.op==='>'?item.values[condition.id]>condition.value:item.values[condition.id]<=condition.value)));
  const stats=outcomeStats(selected);return {rule:cell.rule,...stats,eligible:holdout.length,coverage:holdout.length?selected.length/holdout.length:null};
 }));
 return {...training,features,holdout_end,evaluated_at,holdout_cells,note:'Thresholds are preselected and not ranked. Holdout results are exploratory, not independent forward evidence; repeated inspection can overfit the holdout.'};
}
