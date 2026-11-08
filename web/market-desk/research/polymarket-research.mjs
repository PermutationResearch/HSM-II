import {createHash} from 'node:crypto';

export function polymarketHistoryContentHash(history) {
  return createHash('sha256').update(JSON.stringify({source:history.source,token_id:history.token_id,interval:history.interval,rows:history.rows,excluded_invalid:history.excluded_invalid??null,truncated:history.truncated??null})).digest('hex');
}

// Historical provider timestamps are a user-declared assumption, not evidence of publication time.
export function polymarketResearchDataset(history,assumption,tokenId) {
  if(assumption!=='provider_timestamp_assumed')throw new Error('Explicit provider_timestamp_assumed availability assumption is required');
  if(history?.kind!=='polymarket_history'||typeof tokenId!=='string'||!/^\d{1,78}$/.test(tokenId)||history.token_id!==tokenId)throw new Error('An exact matching outcome token is required');
  if(!Number.isSafeInteger(history.observed_at)||!Array.isArray(history.rows)||history.rows.length>1000||typeof history.source!=='string'||!history.source)throw new Error('A bounded provider history and retrieval time are required');
  const counts=new Map();for(const row of history.rows)if(Number.isSafeInteger(row?.time))counts.set(row.time,(counts.get(row.time)||0)+1);
  let segment=0,previous=null,duplicate_observations=0,invalid=0,gap_breaks=0,valid_pairs=0;const rows=[];
  for(const point of history.rows){
    if(!Number.isSafeInteger(point?.time)||point.time<0||point.time>history.observed_at||!Number.isFinite(point.price)||point.price<0||point.price>1){invalid++;previous=null;continue}
    if(counts.get(point.time)>1){duplicate_observations++;previous=null;continue}
    const delta=previous?point.time-previous.at:null;
    if(!previous||delta<=0||delta>7200){if(previous)gap_breaks++;segment++;previous=null}
    const row={entity:`${tokenId}:segment:${segment}`,at:point.time,facts:{outcome_price:{value:point.price,available_at:point.time,source:history.source}},outcome:{value:null,end_at:null,available_at:null}};
    if(previous){previous.outcome={value:point.price-previous.facts.outcome_price.value,end_at:point.time,available_at:point.time};valid_pairs++}
    rows.push(row);previous=row;
  }
  const content_sha256=polymarketHistoryContentHash(history);
  return {schema:'research-dataset/v1',product:'polymarket',features:[{id:'outcome_price',variant:'provider_history',unit:'outcome_token_price',source:history.source,warmup:'none'}],rows,outcome:{unit:'outcome_token_price_change',description:'Change between consecutive provider prices no more than two hours apart'},costs:{description:'Execution costs, spread, fees and fills are not modeled.',source:'No execution model'},source_coverage:{provider_rows:history.rows.length,retained_rows:rows.length,duplicate_observations,invalid,gap_breaks,valid_pairs,provider_excluded_invalid:history.excluded_invalid??null,provider_truncated:history.truncated??null},provenance:{sha256:createHash('sha256').update(JSON.stringify(history)).digest('hex'),content_sha256,source_schema:'polymarket-clob-price-history',observed_at:history.observed_at,token_id:tokenId,interval:history.interval,availability:'provider timestamp assumed; historical publication and revisions not verified'},note:'Provider history was retrieved retrospectively. Timestamp availability is assumed, not verified; outcome-token price changes are not executable fills, returns or portfolio performance. Rolling transforms reset at gaps and duplicate timestamps.'};
}

export function polymarketHistorySeries(dataset,{entity,evaluated_at,limit=500}) {
  if(typeof entity!=='string'||!entity.trim()||entity.length>100||!Number.isFinite(evaluated_at)||evaluated_at>Date.now()/1000||!Number.isSafeInteger(limit)||limit<1||limit>500)throw Error('Provide an exact segment, past evaluation time and limit 1–500');
  const rows=dataset.rows.filter(row=>row.entity===entity&&row.at<=evaluated_at&&Number.isFinite(row.facts?.outcome_price?.value)&&row.facts.outcome_price.available_at<=row.at).sort((a,b)=>a.at-b.at);
  if(!rows.length)throw Error('No available prices for that segment at the evaluation time');
  return {kind:'polymarket_history_series',entity,evaluated_at,total:rows.length,truncated:rows.length>limit,rows:rows.slice(-limit).map(row=>({at:row.at,price:row.facts.outcome_price.value})),source:dataset.provenance,note:dataset.note};
}
