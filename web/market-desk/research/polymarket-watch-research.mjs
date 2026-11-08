import {createHash} from 'node:crypto';

// Recorded local books only: gaps and failed polls split feature history.
export function polymarketWatchDataset(data,evaluatedAt) {
 const watch=data?.watch,samples=data?.samples;
 if(typeof watch?.id!=='string'||!watch.id||typeof watch.token_id!=='string'||!/^\d{1,78}$/.test(watch.token_id)||!Number.isSafeInteger(watch.frozen_at)||!Number.isSafeInteger(evaluatedAt)||evaluatedAt<watch.frozen_at||evaluatedAt>Math.floor(Date.now()/1000)||!Array.isArray(samples)||samples.length>10000)throw new Error('A recorded watch and past evaluation time are required');
 const counts=new Map();for(const row of samples)if(Number.isSafeInteger(row?.observed_at))counts.set(row.observed_at,(counts.get(row.observed_at)||0)+1);
 const rows=[];let segment=0,previous=null,missing_books=0,invalid_time=0,duplicate_observations=0,gap_breaks=0,valid_pairs=0;
 for(const sample of samples){const at=sample?.observed_at,bid=sample?.best_bid,ask=sample?.best_ask;
  if(!Number.isSafeInteger(at)||at<=watch.frozen_at||at>evaluatedAt){invalid_time++;previous=null;continue}
  if(counts.get(at)>1){duplicate_observations++;previous=null;continue}
  const midpoint=(bid+ask)/2;
  if(!Number.isFinite(bid)||!Number.isFinite(ask)||bid<0||ask>1||bid>ask||!Number.isFinite(sample.midpoint)||Math.abs(sample.midpoint-midpoint)>1e-12){missing_books++;previous=null;continue}
  const delta=previous?at-previous.at:null;if(!previous||delta<=0||delta>900){if(previous)gap_breaks++;segment++;previous=null}
  const source=typeof sample.source==='string'&&sample.source?sample.source:'Polymarket CLOB order book';
  const row={entity:`${watch.token_id}:watch:${watch.id}:segment:${segment}`,at,facts:{midpoint:{value:midpoint,available_at:at,source},spread:{value:ask-bid,available_at:at,source}},outcome:{value:null,end_at:null,available_at:null}};
  if(previous){previous.outcome={value:midpoint-previous.facts.midpoint.value,end_at:at,available_at:at};valid_pairs++}rows.push(row);previous=row;
 }
 return {schema:'research-dataset/v1',product:'polymarket_watch',features:[{id:'midpoint',variant:'recorded_book',unit:'outcome_token_price',source:'Polymarket CLOB order book',warmup:'none'},{id:'spread',variant:'recorded_book',unit:'outcome_token_price',source:'Polymarket CLOB order book',warmup:'none'}],rows,outcome:{unit:'outcome_token_midpoint_change',description:'Change between consecutive locally received book midpoints no more than 15 minutes apart'},costs:{description:'Execution costs, fees, spread costs and fills are not modeled.',source:'No execution model'},source_coverage:{recorded_samples:samples.length,retained_rows:rows.length,missing_books,invalid_time,duplicate_observations,gap_breaks,valid_pairs,truncated:Boolean(data.truncated)},provenance:{sha256:createHash('sha256').update(JSON.stringify(data)).digest('hex'),source_schema:'polymarket-recorded-book-watch',watch_id:watch.id,token_id:watch.token_id,frozen_at:watch.frozen_at,availability:'local book receipt time'},note:'Recorded post-freeze public books, not fills or portfolio performance. Local receipt timestamps do not establish continuous coverage; missing books and gaps over 15 minutes reset rolling features.'};
}

// A segment is already split at failed books, duplicate timestamps and long gaps.
export function polymarketWatchSeries(dataset,{entity,evaluated_at,limit=500}) {
 if(typeof entity!=='string'||!entity.trim()||entity.length>200||!Number.isFinite(evaluated_at)||evaluated_at>Date.now()/1000||!Number.isSafeInteger(limit)||limit<1||limit>500)throw Error('Provide an exact watch segment, past evaluation time and limit 1–500');
 const rows=dataset.rows.filter(row=>row.entity===entity&&row.at<=evaluated_at&&Number.isFinite(row.facts?.midpoint?.value)&&row.facts.midpoint.available_at<=row.at&&Number.isFinite(row.facts?.spread?.value)&&row.facts.spread.available_at<=row.at).sort((a,b)=>a.at-b.at);
 if(!rows.length)throw Error('No recorded observations for that watch segment at the evaluation time');
 const selected=rows.slice(-limit).map(row=>({at:row.at,midpoint:row.facts.midpoint.value,spread:row.facts.spread.value}));
 return {kind:'polymarket_watch_series',entity,evaluated_at,total:rows.length,returned:selected.length,truncated:rows.length>selected.length,segments:[{rows:selected}],source:dataset.provenance,note:dataset.note};
}
