// A display of the recorded review, not a separate financial calculation.
export function polymarketRuleVisual(report){
 if(report?.product!=='polymarket_watch_rules'||!Array.isArray(report.signals)||!report.signals.length||report.signals.length>1000||!Number.isSafeInteger(report.checked_at)||report.checked_at<0||report.checked_at>8640000000000)return null;
 const conditionText=signal=>{
  if(!Array.isArray(signal.rule)||!Array.isArray(signal.features)||!signal.rule.length)return 'Unavailable';
  const label=key=>{const spec=signal.features.find(item=>(item.key??item.id)===key);if(!spec||typeof spec.id!=='string')return null;const transform=spec.transform||'identity';return transform==='identity'?spec.id:`${spec.id} (${transform}${spec.window?` ${spec.window}`:''}${spec.short_window?`, short ${spec.short_window}`:''})`;};
  const parts=signal.rule.map(condition=>{const left=label(condition.id),right=condition.right_id===undefined?(Number.isFinite(condition.value)?String(condition.value):null):label(condition.right_id);return left&&right&&['>','<='].includes(condition.op)?`${left} ${condition.op} ${right}`:null;});
  return parts.every(Boolean)&&parts.join(' and ').length<=300?parts.join(' and '):'Unavailable';
 };
 const eventHistory=signal=>Array.isArray(signal.events)?signal.events.filter(e=>Number.isSafeInteger(e.at)&&e.at>=0&&e.at<=8640000000000&&typeof e.firing==='boolean').slice(-3).map(e=>{const status=e.evidence_status==='observed_change'?'Observed change':e.evidence_status==='initial_observation'?'Initial observation':'Unverified';return `${new Date(e.at*1000).toISOString().replace('.000Z','Z')} · ${e.firing?'Firing':'Not firing'} · ${status}`}).join(' ; ')||'—':'—';
 const utc=at=>Number.isSafeInteger(at)&&at>=0&&at<=8640000000000?new Date(at*1000).toISOString().replace('.000Z','Z'):null;
 const sourceStatus=signal=>{
  const labels={ok:'Current',watch_retired:'Watch retired',truncated:'History truncated',engine_changed:'Calculation version changed',source_changed:'Watch identity changed',assumptions_changed:'Outcome assumptions changed',no_post_freeze_observations:'Awaiting post-freeze observations',error:'Review failed'};
  if(signal.status==='input_unavailable'){
   const missing=Array.isArray(signal.input_sampling?.missing_features)?signal.input_sampling.missing_features.filter(value=>typeof value==='string').slice(0,10):[];
   const attempt=utc(signal.input_sampling?.last_attempt_at);
   return ['Input unavailable',missing.length?`Missing: ${missing.join(', ')}`:null,attempt?`Last attempt: ${attempt}`:null].filter(Boolean).join(' · ');
  }
  if(signal.status==='observation_stale'){
   const age=signal.observation_freshness?.age_seconds,limit=signal.observation_freshness?.threshold_seconds;
   return Number.isSafeInteger(age)&&age>=0&&Number.isSafeInteger(limit)&&limit>=0?`Stale: ${age.toLocaleString('en-US')}s old (limit ${limit.toLocaleString('en-US')}s)`:'Observation stale';
  }
  return labels[signal.status]||'Status unavailable';
 };
 const records=report.signals.map(signal=>({name:typeof signal.name==='string'?signal.name:'Unavailable',token:typeof signal.token_id==='string'?signal.token_id:'Unavailable',rule:conditionText(signal),status:sourceStatus(signal),current:signal.status==='ok'&&typeof signal.latest?.firing==='boolean'?(signal.latest.firing?'Firing':'Not firing'):'Unavailable',last_at:utc(signal.latest?.at),history:eventHistory(signal),samples:Number.isSafeInteger(signal.forward?.samples)&&signal.forward.samples>=0?signal.forward.samples:null,mean:signal.forward?.samples>0&&Number.isFinite(signal.forward.mean)?signal.forward.mean:null}));
 return {kind:'data_grid',title:'Polymarket forward rule monitor',source:'Locally recorded Polymarket CLOB books',observed_at:new Date(report.checked_at*1000).toISOString(),unit:'outcome token midpoint change',assumptions:'Post-freeze midpoint changes, not fills, trading returns or P&L. Execution costs are not modeled. Events show at most three retained entries; unverified entries are not established transitions. Last observation time is in UTC; unavailable inputs are not a current firing state.',grid:{columns:[{key:'name',label:'Rule'},{key:'token',label:'Outcome token'},{key:'rule',label:'Condition'},{key:'status',label:'Source status'},{key:'current',label:'Current state'},{key:'last_at',label:'Last eligible observation (UTC)'},{key:'history',label:'Recent events (UTC)'},{key:'samples',label:'Matured matches'},{key:'mean',label:'Mean midpoint change'}],records}};
}
