import {createHash} from 'node:crypto';
// A pulse is a view of stored monitor observations, not a fresh market query.
const PRODUCTS=['trenches','pinechart','thelma','pinechart_shadow_history','polymarket_watch_rules','polymarket'];
const BASE=new Set(['trenches','pinechart','thelma']);
export function describeRule(rule){
 if(!Array.isArray(rule)||rule.length<1||rule.length>2)return null;
 const parts=rule.map(condition=>{
  if(!condition||typeof condition.id!=='string'||!condition.id||condition.id.length>100||!['>','<='].includes(condition.op))return null;
  const right=condition.right_id===undefined?Number.isFinite(condition.value)?String(condition.value):null:typeof condition.right_id==='string'&&condition.right_id&&condition.right_id.length<=100&&condition.value===undefined?condition.right_id:null;
  return right===null?null:`${condition.id} ${condition.op} ${right}`;
 });
 return parts.every(Boolean)?parts.join(' AND '):null;
}
export function researchMarketPulse(monitors,now=Math.floor(Date.now()/1000),watches=[],{product=null,offset=0,limit=100,expected_source_sha256=null}={}){
 if(!Array.isArray(monitors)||!Number.isFinite(now))throw Error('Monitor records and evaluation time are required');
 if(!Array.isArray(watches))throw Error('Polymarket watches must be an array');
 if(product!==null&&!PRODUCTS.includes(product))throw Error('Unknown pulse product');
 if(!Number.isSafeInteger(offset)||offset<0||!Number.isSafeInteger(limit)||limit<1||limit>100)throw Error('Offset must be non-negative and limit must be 1–100');
 const products=product?[product]:PRODUCTS;
 const workspace=products.some(key=>BASE.has(key))?monitors.find(row=>row.product==='workspace'):null;
 const snapshot={product,workspace:workspace?{status:workspace.status,checked_at:workspace.checked_at}:null,monitors:products.map(key=>{const row=monitors.find(item=>item.product===key);return row?{product:key,status:row.status,checked_at:row.checked_at,report:row.report}:null}),watches:products.includes('polymarket')?watches.map(({id,name,active,token_id,threshold,op,frozen_at,latest})=>({id,name,active,token_id,threshold,op,frozen_at,latest})):[]};
 const source_sha256=createHash('sha256').update(JSON.stringify(snapshot)).digest('hex');
 if(expected_source_sha256!==null&&expected_source_sha256!==source_sha256)throw Error('Monitor snapshot changed; restart pagination');
 const signals=[],sources=[];let total=0;
 for(const product of products){
  const monitor=monitors.find(row=>row.product===product),checked=monitor?.checked_at;
  const recent=Number.isFinite(checked)&&checked<=now&&now-checked<=900;
  sources.push({product,status:monitor?.status||'not_recorded',checked_at:Number.isFinite(checked)?checked:null,monitor_recent:recent});
  const entries=product==='polymarket'?watches.filter(w=>w.active).map(w=>({...w,status:'ok',observation_freshness:{status:Number.isFinite(w.latest?.observed_at)&&w.latest.observed_at<=now&&now-w.latest.observed_at<=900&&typeof w.latest?.firing==='boolean'?'fresh':'unavailable'},latest:{...w.latest,at:w.latest?.observed_at}})):Array.isArray(monitor?.report?.signals)?monitor.report.signals:[];
  for(const signal of entries){
   total++;if(total<=offset||signals.length>=limit)continue;
   const latest=signal.latest,entity=latest?.entity||signal.coin||signal.token_id||null;
   const validCondition=product==='polymarket'&&['<','<=','>','>='].includes(signal.op)&&Number.isFinite(signal.threshold)&&signal.threshold>=0&&signal.threshold<=1;
   const reasons=[];
   if(!recent)reasons.push('Monitor review is missing, stale or in the future');
   if(BASE.has(product)&&workspace?.status==='error'&&(!Number.isFinite(workspace.checked_at)||(workspace.checked_at<=now&&(!Number.isFinite(checked)||workspace.checked_at>=checked))))reasons.push('Latest workspace review failed at or after this product review');
   if(['error','not_configured','source_unavailable'].includes(monitor?.status))reasons.push('Monitor source is unavailable');
   const pollError=product==='polymarket'&&monitor?.report?.errors?.find(error=>error.id===signal.id);if(pollError)reasons.push(`Latest poll failed: ${String(pollError.error||'unavailable').slice(0,120)}`);
   if(BASE.has(product)&&signal.calculation_version!=='matched')reasons.push('Calculation version is unverified or changed');
   if(product==='polymarket'&&!validCondition)reasons.push('Watch threshold is unavailable');
   if(signal.status!==(BASE.has(product)?'observed':'ok'))reasons.push(`Signal status: ${String(signal.status||'unavailable').slice(0,60)}`);
   if(signal.input_sampling?.last_sample?.eligible===false)reasons.push('Latest sampled input was ineligible');
   if(signal.observation_freshness?.status!=='fresh')reasons.push('Observation freshness is stale or unassessed');
   if(!Number.isFinite(latest?.at)||latest.at>now||now-latest.at>900)reasons.push('Observation time is missing, stale or in the future');
   if(typeof entity!=='string'||!entity)reasons.push('Observation entity is unavailable');
   if(typeof latest?.firing!=='boolean')reasons.push('Observed firing state is unavailable');
   const reason=reasons.length?reasons.join('; '):null;
   signals.push({id:String(signal.id||'').slice(0,100),name:String(signal.name||'Unnamed signal').slice(0,100),product,entity:typeof entity==='string'?entity.slice(0,100):null,condition:product==='polymarket'?(validCondition?`Midpoint ${signal.op} ${signal.threshold}`:null):describeRule(signal.rule),last_midpoint:product==='polymarket'&&Number.isFinite(latest?.midpoint)&&latest.midpoint>=0&&latest.midpoint<=1?latest.midpoint:null,observed_at:Number.isFinite(latest?.at)?latest.at:null,state:reason?'unknown':latest.firing?'firing':'not_firing',reason});
  }
 }
 const counts={firing:0,not_firing:0,unknown:0};for(const signal of signals)counts[signal.state]++;
 return {schema:'research-market-pulse/v1',as_of:now,product,source_sha256,offset,limit,next_offset:offset+signals.length<total?offset+signals.length:null,sources,signals,counts,total_signals:total,truncated:offset>0||total>signals.length,note:'Stored monitor observations only, not a live query or trade recommendation. Counts cover displayed signals. Products use distinct sources, timing and execution assumptions; no cross-product performance is aggregated.'};
}
