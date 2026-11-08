// Inspect normalized observations without turning late facts into decision-time evidence.
const knownOutcome=(row,evaluatedAt)=>Number.isFinite(row.outcome?.value)&&Number.isFinite(row.outcome?.end_at)&&row.outcome.end_at>row.at&&Number.isFinite(row.outcome?.available_at)&&row.outcome.available_at>=row.outcome.end_at&&row.outcome.available_at<=evaluatedAt;
export function listObservationEvidence(dataset,{evaluated_at,entity,offset=0,limit=25}) {
  if(!Number.isFinite(evaluated_at)||evaluated_at>Date.now()/1000||!Number.isSafeInteger(offset)||offset<0||!Number.isSafeInteger(limit)||limit<1||limit>50||(entity!==undefined&&(typeof entity!=='string'||!entity.trim()||entity.length>200)))throw new Error('Provide a past evaluation time, optional entity, nonnegative offset and limit 1–50');
  const candidates=dataset.rows.filter(row=>typeof row.entity==='string'&&row.entity&&Number.isFinite(row.at)&&row.at<=evaluated_at&&(!entity||row.entity===entity));
  const counts=new Map();for(const row of candidates){const key=JSON.stringify([row.entity,row.at]);counts.set(key,(counts.get(key)||0)+1)}
  candidates.sort((a,b)=>b.at-a.at||a.entity.localeCompare(b.entity));
  const rows=candidates.slice(offset,offset+limit).map(row=>({entity:row.entity,at:row.at,ambiguous:counts.get(JSON.stringify([row.entity,row.at]))>1,available_features:Object.entries(row.facts||{}).filter(([,fact])=>Number.isFinite(fact?.value)&&Number.isFinite(fact?.available_at)&&fact.available_at<=row.at&&typeof fact.source==='string'&&fact.source.length>0).map(([id])=>id),outcome_status:knownOutcome(row,evaluated_at)?'available':'unavailable'}));
  return {product:dataset.product,evaluated_at,total:candidates.length,offset,limit,rows,excluded_untimestamped:dataset.rows.filter(row=>!Number.isFinite(row.at)||!row.entity).length,source:dataset.provenance,note:['Observation metadata only; inspect a non-ambiguous row for recorded facts and source evidence.',dataset.provenance?.historical_availability].filter(Boolean).join(' ')};
}
export function observationEvidence(dataset,{entity,at,evaluated_at}) {
  if(typeof entity!=='string'||!entity.trim()||!Number.isFinite(at)||!Number.isFinite(evaluated_at)||evaluated_at>Date.now()/1000||at>evaluated_at)throw new Error('Provide an entity and past observation and evaluation times');
  const matches=dataset.rows.filter(row=>row.entity===entity&&row.at===at);
  if(matches.length!==1)throw new Error(matches.length?'Observation is ambiguous at this timestamp':'Observation not found');
  const row=matches[0],facts=Object.fromEntries(Object.entries(row.facts||{}).map(([id,fact])=>{
    const valid=Number.isFinite(fact?.value)&&Number.isFinite(fact?.available_at)&&fact.available_at<=at&&typeof fact.source==='string'&&fact.source.length>0;
    const refs=Array.isArray(fact?.filings)?fact.filings:[];
    const filings=refs.filter(ref=>Number.isFinite(ref.observed_at)&&ref.observed_at<=at&&typeof ref.url==='string'&&/^https:\/\/www\.sec\.gov\/Archives\//.test(ref.url));
    return [id,{status:fact?.invalid_provenance?'invalid_provenance':valid?'available':Number.isFinite(fact?.available_at)&&fact.available_at>at?'late':'missing',value:valid?fact.value:null,available_at:Number.isFinite(fact?.available_at)?fact.available_at:null,source:typeof fact?.source==='string'?fact.source:null,...(refs.length?{filings,excluded_filing_references:refs.length-filings.length}:{}),...(valid&&Number.isSafeInteger(fact.eligible_managers)?{eligible_managers:fact.eligible_managers}:{}),...(valid&&Number.isSafeInteger(fact.excluded_managers)?{excluded_managers:fact.excluded_managers}:{})}];
  }));
  const outcome=row.outcome,known=knownOutcome(row,evaluated_at);
  return {product:dataset.product,entity,at,evaluated_at,facts,outcome:known?{status:'available',value:outcome.value,end_at:outcome.end_at,available_at:outcome.available_at,unit:dataset.outcome.unit}:{status:'unavailable',unit:dataset.outcome.unit},source:dataset.provenance,costs:dataset.costs,note:['This describes recorded evidence, not verified portfolio performance or proof that the source was complete.',dataset.provenance?.historical_availability].filter(Boolean).join(' ')};
}
