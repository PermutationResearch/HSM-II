// Exploratory community data with an explicit, unverified historical availability assumption.
import { createHash } from 'node:crypto';
export function freeCryptoDataset(data,assumption) {
  if(assumption!=='next_day_assumed')throw new Error('Explicit next_day_assumed availability assumption is required');
  if(!Array.isArray(data?.rows)||!Array.isArray(data.metrics)||!data.metrics.includes('PriceUSD'))throw new Error('PriceUSD must be included to calculate forward outcomes');
  const points=data.rows.map(row=>({time:Date.parse(row.time)/1000,values:row.values})).filter(row=>Number.isFinite(row.time)).sort((a,b)=>a.time-b.time),rows=[],counts=new Map();
  for(const point of points)counts.set(point.time,(counts.get(point.time)||0)+1);
  let segment=0,previous=null,duplicate_observations=0,consecutive_price_pairs=0;
  for(const current of points) {
    if(counts.get(current.time)>1){duplicate_observations++;previous=null;continue;}
    if(!previous||current.time-previous.time!==86400){segment++;previous=null;}
    const at=current.time+86400,row={entity:`${data.asset}:segment:${segment}`,at,facts:Object.fromEntries(data.metrics.map(id=>[id,{value:current.values?.[id],available_at:at,source:data.source}])),outcome:{value:null,end_at:null,available_at:null}};
    if(previous){const a=previous.point.values?.PriceUSD,b=current.values?.PriceUSD;if(Number.isFinite(a)&&a>0&&Number.isFinite(b)&&b>0){previous.row.outcome={value:(b/a-1)*100,end_at:at,available_at:at};consecutive_price_pairs++;}}
    rows.push(row);previous={time:current.time,point:current,row};
  }
  const content_sha256=createHash('sha256').update(JSON.stringify({source:data.source,asset:data.asset,metrics:data.metrics,rows:data.rows,has_more:Boolean(data.has_more)})).digest('hex');
  return {schema:'research-dataset/v1',product:'free_crypto',features:data.metrics.map(id=>({id,variant:'community',unit:id==='PriceUSD'?'usd':'provider_defined',source:data.source,warmup:'provider dependent'})),rows,outcome:{unit:'daily_return_pct',description:'Next consecutive daily PriceUSD change; exploratory timing proxy'},costs:{description:'Fees, slippage and execution costs are not modeled.',source:'Coin Metrics Community'},source_coverage:{returned:data.rows.length,valid_timestamps:points.length,duplicate_observations,consecutive_price_pairs,first_time:points.length?new Date(points[0].time*1000).toISOString():null,last_time:points.length?new Date(points.at(-1).time*1000).toISOString():null,has_more:Boolean(data.has_more)},provenance:{sha256:createHash('sha256').update(JSON.stringify(data)).digest('hex'),content_sha256,source_schema:'coinmetrics-community',observed_at:data.observed_at,availability:'assumed, not verified'},note:'Community license is non-commercial. Historical observations were fetched now; next-day availability is an explicit unverified assumption, not point-in-time evidence. Rolling features reset across missing or duplicate days.'};
}

// A chart uses provider metric dates, with assumed availability kept separately.
export function freeCryptoSeries(dataset,{entity,metric,evaluated_at,limit=500}) {
  if(typeof entity!=='string'||!entity.trim()||entity.length>100||typeof metric!=='string'||!dataset.features.some(feature=>feature.id===metric)||!Number.isFinite(evaluated_at)||evaluated_at>Date.now()/1000||!Number.isSafeInteger(limit)||limit<1||limit>500)throw Error('Provide an exact segment, metric, past evaluation time and limit 1–500');
  const candidates=dataset.rows.filter(row=>row.entity===entity&&Number.isFinite(row.at)&&row.at<=evaluated_at).sort((a,b)=>a.at-b.at);
  if(!candidates.length)throw Error('No recorded observations for that segment at the evaluation time');
  const valid=row=>Number.isFinite(row.facts?.[metric]?.value)&&Number.isFinite(row.facts[metric].available_at)&&row.facts[metric].available_at<=row.at&&typeof row.facts[metric].source==='string'&&row.facts[metric].source.length>0;
  const total=candidates.filter(valid).length,selected=candidates.slice(-limit),segments=[];let previous=null;
  for(const row of selected){if(!valid(row)){previous=null;continue}if(!previous||row.at-previous!==86400)segments.push({rows:[]});segments.at(-1).rows.push({at:row.at-86400,available_at:row.facts[metric].available_at,value:row.facts[metric].value});previous=row.at;}
  if(!total)throw Error('No available values for that metric and segment');
  return {kind:'free_crypto_series',entity,metric,evaluated_at,total,returned:segments.reduce((sum,segment)=>sum+segment.rows.length,0),truncated:candidates.length>selected.length,segments,unit:dataset.features.find(feature=>feature.id===metric).unit,source:dataset.provenance,note:dataset.note};
}
