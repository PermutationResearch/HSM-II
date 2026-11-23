import {createHash} from 'node:crypto';

// Provider history is retrospective; it does not establish historical availability or fills.
export function studyPolymarketThreshold(history,{token_id,split,threshold,op}) {
 if(history?.kind!=='polymarket_history'||history.token_id!==token_id||typeof token_id!=='string'||!/^\d{1,78}$/.test(token_id))throw Error('An exact matching outcome token is required');
 if(!Number.isSafeInteger(history.observed_at)||!Array.isArray(history.rows)||typeof history.source!=='string')throw Error('History source and retrieval time are required');
 if(!Number.isSafeInteger(split)||split<0||split>history.observed_at||!Number.isFinite(threshold)||threshold<0||threshold>1||!['<','<=','>','>='].includes(op))throw Error('Provide a valid chronological split, threshold and operator');
 const rows=history.rows,excluded={gap_or_duplicate:0,crossing_split:0,after_retrieval:0,invalid:0};
 const accumulator=()=>({eligible:0,selected:0,sum:0,baseline_sum:0,positive:0});const train=accumulator(),holdout=accumulator();
 for(let i=0;i+1<rows.length;i++){
  const a=rows[i],b=rows[i+1];
  if(!Number.isSafeInteger(a?.time)||!Number.isSafeInteger(b?.time)||![a?.price,b?.price].every(p=>typeof p==='number'&&Number.isFinite(p)&&p>=0&&p<=1)){excluded.invalid++;continue}
  if(a.time>history.observed_at||b.time>history.observed_at){excluded.after_retrieval++;continue}
  const gap=b.time-a.time;if(gap<=0||gap>7200){excluded.gap_or_duplicate++;continue}
  if(a.time<split&&b.time>=split){excluded.crossing_split++;continue}
  const window=a.time<split?train:holdout,change=b.price-a.price;window.eligible++;window.baseline_sum+=change;
  const match=op==='<'?a.price<threshold:op==='<='?a.price<=threshold:op==='>'?a.price>threshold:a.price>=threshold;
  if(match){window.selected++;window.sum+=change;if(change>0)window.positive++}
 }
 const finish=({eligible,selected,sum,baseline_sum,positive})=>({eligible,selected,mean_change:selected?sum/selected:null,baseline_mean_change:eligible?baseline_sum/eligible:null,positive:selected?positive:null});
 return {schema:'polymarket-threshold-study/v1',token_id,source:history.source,observed_at:history.observed_at,interval:history.interval,fidelity_minutes:history.fidelity_minutes,split,threshold,op,unit:'outcome_token_price_change',train:finish(train),holdout:finish(holdout),excluded,coverage:{provider_rows:rows.length,provider_excluded_invalid:history.excluded_invalid??null,provider_truncated:history.truncated??null,last_observation_has_no_outcome:true},source_sha256:createHash('sha256').update(JSON.stringify(history)).digest('hex'),costs:'Execution costs, spread, fees and fills are not modeled.',note:'Retrospective provider prices are not executable fills or verified point-in-time history. Changes are token-price differences, not returns or portfolio performance. Only consecutive observations at most two hours apart are paired.'};
}
