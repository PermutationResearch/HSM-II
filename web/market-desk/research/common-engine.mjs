// Shared, observation-time research core. Inputs and outcomes retain product-specific meaning.
import { createHash } from 'node:crypto';
const finite = Number.isFinite;
const MAX_TRANSFORM_WINDOW = 730;
export const featureKey = spec => spec.key ?? spec.id;
const avg = xs => xs.length ? xs.reduce((a,b)=>a+b,0)/xs.length : null;
const quantile = (values, q) => { const xs = [...values].sort((a,b)=>a-b); return xs[Math.floor((xs.length-1)*q)]; };
const stamp = value => typeof value === 'string' && /T.*(?:Z|[+-]\d\d:\d\d)$/.test(value) ? Date.parse(value)/1000 : null;
function normalizeDecisionFact(fact, decisionAt) {
  const filings=Array.isArray(fact?.filings)?fact.filings.map(filing=>({accession:filing?.accession,url:filing?.url,observed_at:stamp(filing?.observed_at)})):null;
  const requiresFilings=fact?.source==='observed SEC 13F manager snapshots';
  const invalid=(requiresFilings&&(!filings||!Number.isSafeInteger(fact.eligible_managers)||fact.eligible_managers<1||filings.length!==fact.eligible_managers))||(filings!==null&&filings.some(filing=>!finite(filing.observed_at)||!finite(decisionAt)||filing.observed_at>decisionAt||typeof filing.url!=='string'||!/^https:\/\/www\.sec\.gov\/Archives\//.test(filing.url)));
  return {value:fact?.value,available_at:invalid?null:stamp(fact?.available_at),source:fact?.source,...(filings?{filings}:{}),...(invalid?{invalid_provenance:true}:{}),...(Number.isSafeInteger(fact?.eligible_managers)?{eligible_managers:fact.eligible_managers}:{}),...(Number.isSafeInteger(fact?.excluded_managers)?{excluded_managers:fact.excluded_managers}:{})};
}
function normalizeDecisionOutcome(outcome) {
  const end=stamp(outcome?.horizon_end), stock=stamp(outcome?.observed_at), benchmark=stamp(outcome?.benchmark_observed_at);
  const valid=[end,stock,benchmark].every(finite) && stock>=end && benchmark>=end;
  return {value:finite(outcome?.return_pct)&&finite(outcome?.benchmark_return_pct)?outcome.return_pct-outcome.benchmark_return_pct:null,end_at:end,available_at:valid?Math.max(stock,benchmark):null};
}
export function normalizeDataset(product, input) {
  let features, rows, outcome, costs;
  if (product === 'pinechart') {
    if (input?.schema !== 'hip4-regime-study/v1' || !Array.isArray(input.rows)) throw new Error('Expected a HIP-4 regime study');
    const ids = ['meanSpread','meanTopDepth','meanAbsoluteMidMove','timeToExpiryMinutes'];
    const units={meanSpread:'binary_price',meanTopDepth:'contracts',meanAbsoluteMidMove:'binary_price',timeToExpiryMinutes:'minutes'};
    features = ids.map(id=>({id,variant:'baseline',unit:units[id],source:'local HIP-4 recording',warmup:'first five-minute window'}));
    rows = input.rows.map(r=>{ const result = r.results?.find(x=>x.scenario==='baseline' && x.quoteMode==='near_best' && x.settled); const at = r.featureWindow?.cutoff/1000; return {
      entity:String(r.marketId), at: r.availability === 'local_receipt' ? at : null,
      facts:Object.fromEntries(ids.map(id=>[id,{value:r.featureWindow?.[id],available_at:at,source:'local HIP-4 recording'}])),
      outcome:{value:result?.netPnl,end_at:r.expiry/1000,available_at:result?.settlementTime/1000},
    }; });
    outcome={unit:'modeled_net_pnl_usd',description:'baseline near-best independent simulated market P&L'};
    costs={description:'Replay fees and fill assumptions included; latency and queue modeled; no live execution.',source:'hip4-regime-study/v1'};
  } else if (product === 'thelma' && Array.isArray(input?.decisions) && input.decisions.length && input.decisions.every(r => !r.factors && typeof r.as_of === 'string' && r.outcomes && typeof r.outcomes === 'object')) {
    // The ledger THELMA writes today (2026-11-10): a date (as_of), the decision's own numbers and raw forward returns by
    // trading-day horizon, with no factors and no benchmark. Assumed: a decision is known at its day's US close (21:00
    // UTC) and a return at the close of the day it was observed. The outcome is the raw 21-day return, not excess.
    const ids=['predicted_return_pct','target_weight','current_weight','delta_weight','estimated_cost_bps'].filter(id=>input.decisions.some(r=>finite(r[id])));
    const close=day=>/^\d{4}-\d{2}-\d{2}$/.test(day||'')?Date.parse(`${day}T21:00:00Z`)/1000:null;
    features=ids.map(id=>({id,variant:'observed',unit:id.endsWith('_pct')?'percent':id.endsWith('_bps')?'basis_points':'portfolio_weight_fraction',sources:['THELMA decision ledger'],warmup:'none'}));
    rows=input.decisions.map(r=>{const at=close(r.as_of),o=r.outcomes?.['21'];return {entity:String(r.symbol||''),at,facts:Object.fromEntries(ids.map(id=>[id,{value:finite(r[id])?r[id]:null,available_at:at,source:'THELMA decision ledger'}])),outcome:{value:finite(o?.return_pct)?o.return_pct:null,end_at:close(o?.observed_on),available_at:close(o?.observed_on)}}});
    outcome={unit:'percent',description:'raw return over 21 trading days after the decision (no benchmark in this ledger)'};
    costs={description:'Not modeled; estimated_cost_bps is the ledger\'s own estimate.',source:'THELMA decision ledger'};
  } else if (product === 'thelma') {
    if (!Array.isArray(input?.decisions)) throw new Error('Expected THELMA decision ledger');
    const ids=[...new Set(input.decisions.flatMap(r=>Object.keys(r.factors || {})))].sort();
    features=ids.map(id=>({id,variant:'observed',unit:({target_weight_delta:'portfolio_weight_fraction',filing_manager_count_observed:'managers'})[id] || 'not_declared',sources:[...new Set(input.decisions.map(r=>r.factors?.[id]?.source).filter(Boolean))].sort(),warmup:'source dependent'}));
    rows=input.decisions.map(r=>({entity:String(r.symbol || ''),at:stamp(r.decision_at),facts:Object.fromEntries(ids.map(id=>[id,normalizeDecisionFact(r.factors?.[id],stamp(r.decision_at))])),outcome:normalizeDecisionOutcome(r.outcome)}));
    outcome={unit:'percentage_points',description:'decision return minus matched benchmark return'};
    costs={description:'Not modeled; delayed adjusted daily bars are not executable prices.',source:'THELMA decision ledger'};
  } else if (product === 'trenches') {
    if (input?.schema !== 'trenches-private-research-dataset/v1' || !Array.isArray(input.rows)) throw new Error('Expected a private Trenches research dataset');
    features=input.features; rows=input.rows; outcome=input.outcome; costs=input.costs;
  } else throw new Error('Unknown product');
  if (!Array.isArray(features) || !outcome?.unit || !costs?.description) throw new Error('Dataset must declare features, outcome unit and costs');
  const hash=createHash('sha256').update(JSON.stringify(input)).digest('hex');
  return {schema:'research-dataset/v1',product,features,rows,outcome,costs,source_coverage:input.source_coverage || (product==='pinechart'?{study_errors:Array.isArray(input.errors)?input.errors.length:0}:null),provenance:{sha256:hash,source_schema:input.schema || input.version || 'decision-ledger'}};
}
function transformValue(spec,prior,current) {
  const kind=spec.transform||'identity',window=spec.window;
  if(kind==='identity')return {value:current};
  if(kind==='delta')return prior.length<window?{warmup:true}:{value:current-prior[prior.length-window]};
  const needed=kind==='rsi'?window:window-1;
  if(prior.length<needed)return {warmup:true};
  const values=[...prior.slice(-needed),current];
  if(kind==='rsi'){
    let gain=0,loss=0;for(let i=1;i<values.length;i++){const change=values[i]-values[i-1];gain+=Math.max(0,change);loss+=Math.max(0,-change);}
    const value=gain+loss===0?50:100*gain/(gain+loss);return finite(value)?{value}:{undefined:true};
  }
  if(kind==='percentile'){const less=values.filter(value=>value<current).length,equal=values.filter(value=>value===current).length;return {value:100*(less+equal/2)/values.length};}
  if(kind==='sma_diff'||kind==='sma_above_streak')return {value:avg(values.slice(-spec.short_window))-avg(values)};
  const mean=avg(values),variance=values.reduce((sum,value)=>sum+(value-mean)**2,0)/values.length,sd=Math.sqrt(variance);
  const value=kind==='sma'?mean:kind==='stddev'?sd:sd>0?(current-mean)/sd:null;
  return finite(value)?{value}:{undefined:true};
}
export function prepare(dataset, specs, evaluatedAt) {
  if (!finite(evaluatedAt) || evaluatedAt>Date.now()/1000 || !Array.isArray(specs) || !specs.length || specs.length>12) throw new Error('Provide a past evaluation time and 1–12 feature specs');
  const ids=new Set(dataset.features.map(f=>f.id));
  for (const s of specs) {const kind=s.transform||'identity';if (!ids.has(s.id) || (s.key!==undefined&&(typeof s.key!=='string'||! /^[A-Za-z][A-Za-z0-9_.-]{0,99}$/.test(s.key))) || !['identity','delta','sma','sma_diff','sma_above_streak','percentile','zscore','stddev','rsi'].includes(kind) || (kind==='sma_above_streak'&&dataset.product!=='free_crypto') || (kind!=='identity' && (!Number.isSafeInteger(s.window) || s.window<(kind==='delta'?1:2) || s.window>MAX_TRANSFORM_WINDOW)) || (['sma_diff','sma_above_streak'].includes(kind)&&(!Number.isSafeInteger(s.short_window)||s.short_window<1||s.short_window>=s.window))) throw new Error('Invalid feature or transform');}
  if (new Set(specs.map(featureKey)).size!==specs.length) throw new Error('Feature keys must be unique');
  const coverage=Object.fromEntries(specs.map(s=>[featureKey(s),{available:0,missing:0,late:0,warmup:0,undefined_transform:0}]));
  const excluded={invalid_time:0,missing_outcome:0}; const history=new Map(); const rows=[], observed=[];
  for (const r of [...dataset.rows].sort((a,b)=>(a.at ?? Infinity)-(b.at ?? Infinity))) {
    if (!finite(r.at) || r.at>evaluatedAt || !r.entity) {excluded.invalid_time++;continue;}
    const values={};
    for (const s of specs) {
      const key=featureKey(s), f=r.facts?.[s.id], c=coverage[key], hkey=JSON.stringify([r.entity,key]), h=history.get(hkey)||{at:r.at,prior:[],current:[]}, historyLimit=(s.transform||'identity')==='identity'?1:s.window;
      if (!finite(f?.value) || !finite(f?.available_at) || !f?.source) {c.missing++;if(dataset.product==='free_crypto')history.delete(hkey);}
      else if (f.available_at>r.at) {c.late++;if(dataset.product==='free_crypto')history.delete(hkey);}
      else {
        if (h.at!==r.at) {h.prior=h.prior.concat(h.current).slice(-historyLimit);h.current=[];h.at=r.at;}
        const transformed=transformValue(s,h.prior,f.value);
        h.current.push(f.value);if(h.current.length>historyLimit)h.current.shift();history.set(hkey,h);
        if (transformed.warmup)c.warmup++;else if(!finite(transformed.value))c.undefined_transform++;else {if(s.transform==='sma_above_streak')h.streak=transformed.value>0?(h.streak||0)+1:0;values[key]=s.transform==='sma_above_streak'?h.streak:transformed.value;c.available++;}
      }
    }
    observed.push({entity:r.entity,at:r.at,values});
    const o=r.outcome;
    if (!finite(o?.value) || !finite(o?.end_at) || !finite(o?.available_at) || o.end_at<=r.at || o.available_at<o.end_at || o.available_at>evaluatedAt) {excluded.missing_outcome++;continue;}
    rows.push({entity:r.entity,at:r.at,values,outcome:o.value,outcome_end:o.end_at,outcome_at:o.available_at,notional_usd:o.notional_usd,pnl_usd:o.pnl_usd});
  }
  return {rows,observed,coverage:{input:dataset.rows.length,outcome_eligible:rows.length,features:coverage,excluded}};
}
const match=(row,rule)=>rule.every(c=>{const right=c.right_id===undefined?c.value:row.values[c.right_id];return finite(row.values[c.id])&&finite(right)&&(c.op==='>'?row.values[c.id]>right:row.values[c.id]<=right);});
function stats(rows,rule=[]) {
  const usable=rows.filter(r=>match(r,rule)), values=usable.map(r=>r.outcome), positive=values.filter(v=>v>0);
  const sorted=[...values].sort((a,b)=>a-b),middle=Math.floor(sorted.length/2),median=!sorted.length?null:sorted.length%2?sorted[middle]:sorted[middle-1]/2+sorted[middle]/2;
  return {samples:usable.length,eligible:rows.length,coverage:rows.length?usable.length/rows.length:null,mean:avg(values),median,
    positive_count:positive.length,positive_rate:values.length?positive.length/values.length:null,positive_mean:avg(positive)};
}
export function checkData(dataset,specs,evaluatedAt) {const p=prepare(dataset,specs,evaluatedAt);return {schema:'research-check/v1',product:dataset.product,features:specs,coverage:p.coverage,source_coverage:dataset.source_coverage,label_baseline:{...stats(p.rows),definition:'outcome greater than zero; positive_mean is an optimistic per-observation selection, not a portfolio return'},outcome:dataset.outcome,costs:dataset.costs,provenance:dataset.provenance};}
export function scoreRule(dataset,{features,rule,split,evaluated_at,train_start=null,holdout_end=null,embargo_seconds=0}) {
  const p=prepare(dataset,features,evaluated_at); validRule(rule,features); if (!finite(split)||split>=evaluated_at) throw new Error('Invalid split');
  if (!Number.isSafeInteger(embargo_seconds)||embargo_seconds<0||!Number.isFinite(split-embargo_seconds)) throw new Error('Invalid embargo');
  if(train_start!==null&&(!finite(train_start)||train_start>=split))throw new Error('Invalid training start');
  if (holdout_end!==null&&(!finite(holdout_end)||holdout_end<=split||holdout_end>evaluated_at)) throw new Error('Invalid holdout end');
  const train=p.rows.filter(r=>(train_start===null||r.at>=train_start)&&r.at<split && r.outcome_at<split-embargo_seconds), test=p.rows.filter(r=>r.at>=split&&(holdout_end===null||(r.at<holdout_end&&r.outcome_end<holdout_end)));
  const required=[...new Set(rule.flatMap(condition=>[condition.id,...(condition.right_id===undefined?[]:[condition.right_id])]))],complete=rows=>rows.filter(row=>required.every(key=>finite(row.values[key])));
  const feature_definitions=features.map(spec=>{const transform=spec.transform||'identity',source=dataset.features.find(feature=>feature.id===spec.id);return {key:featureKey(spec),id:spec.id,transform,...(spec.window!==undefined?{window:spec.window}:{}),...(spec.short_window!==undefined?{short_window:spec.short_window}:{}),unit:transform==='sma_above_streak'?'consecutive_days':['zscore','rsi','percentile'].includes(transform)?'dimensionless':source?.unit||'not_declared'};});
  return {schema:'research-score/v1',product:dataset.product,feature_definitions,rule,train_start,split,holdout_end,embargo_seconds,evaluated_at,train:stats(train,rule),holdout:stats(test,rule),baseline:{train:stats(train),holdout:stats(test)},rule_feature_baseline:{train:stats(complete(train)),holdout:stats(complete(test))},outcome:dataset.outcome,costs:dataset.costs,coverage:p.coverage,provenance:dataset.provenance,note:'Exploratory, not causal or independently frozen forward evidence. Rule-feature baselines include only rows with the features used by the rule. A fixed holdout excludes outcomes ending at or after its end; outcome availability must be no later than evaluation.'};
}
function validRule(rule,features) {const keys=new Set(features.map(featureKey));const family=key=>{const kind=features.find(s=>featureKey(s)===key)?.transform;return kind==='sma_above_streak'?'consecutive_days':['zscore','rsi','percentile'].includes(kind)?'dimensionless':'source';};if (!Array.isArray(rule)||rule.length<1||rule.length>2||rule.some(c=>!keys.has(c.id)||!['>','<='].includes(c.op)||(c.right_id===undefined?!finite(c.value):(!keys.has(c.right_id)||c.right_id===c.id||c.value!==undefined||features.find(s=>featureKey(s)===c.id)?.id!==features.find(s=>featureKey(s)===c.right_id)?.id||family(c.id)!==family(c.right_id))))||new Set(rule.map(c=>c.id)).size!==rule.length) throw new Error('Rule requires one or two distinct feature thresholds or comparisons');}
export function reviewForward(dataset, {features,rule,frozen_at,evaluated_at}) {
  validRule(rule,features);
  if (!finite(frozen_at) || frozen_at>evaluated_at) throw new Error('Invalid freeze time');
  const p=prepare(dataset,features,evaluated_at), observed=p.observed.filter(r=>r.at>frozen_at && rule.every(c=>finite(r.values[c.id])&&(c.right_id===undefined||finite(r.values[c.right_id]))));
  const latest=observed.at(-1), forward=p.rows.filter(r=>r.at>frozen_at);
  return {observations:observed.length,observation_states:observed.map(r=>({entity:r.entity,at:r.at,firing:match(r,rule)})),latest:latest?{at:latest.at,firing:match(latest,rule)}:null,forward:stats(forward,rule),coverage:p.coverage};
}
export function compareRuleOverlap(dataset,{features,left,right,evaluated_at}) {
  validRule(left,features);validRule(right,features);
  const observed=prepare(dataset,features,evaluated_at).observed.filter(row=>[...left,...right].every(c=>finite(row.values[c.id])&&(c.right_id===undefined||finite(row.values[c.right_id]))));
  let both=0,either=0;for(const row of observed){const a=match(row,left),b=match(row,right);if(a&&b)both++;if(a||b)either++;}
  return {eligible:observed.length,both,either,jaccard:either?both/either:null};
}
export function sensitivity(dataset,{features,axes,split,evaluated_at,train_start=null,embargo_seconds=0}) {
  if (!Array.isArray(axes)||axes.length<1||axes.length>2||axes.some(a=>!Array.isArray(a.thresholds)||!a.thresholds.length||a.thresholds.length>11||!a.thresholds.every(finite))) throw new Error('Provide one or two bounded threshold axes');
  const p=prepare(dataset,features,evaluated_at); if (!finite(split)||split>=evaluated_at) throw new Error('Invalid split');
  if(train_start!==null&&(!finite(train_start)||train_start>=split))throw new Error('Invalid training start');
  if(!Number.isSafeInteger(embargo_seconds)||embargo_seconds<0||!finite(split-embargo_seconds))throw new Error('Invalid embargo');
  const train=p.rows.filter(r=>(train_start===null||r.at>=train_start)&&r.at<split&&r.outcome_at<split-embargo_seconds);
  const cells=(axes[1]?.thresholds||[null]).map(y=>axes[0].thresholds.map(x=>{ const rule=axes.map((a,i)=>({id:a.id,op:a.op,value:i?y:x}));validRule(rule,features);return {rule,...stats(train,rule)};}));
  return {schema:'research-sensitivity/v1',product:dataset.product,axes,cells,train_start,split,embargo_seconds,evaluated_at,outcome:dataset.outcome,costs:dataset.costs,coverage:p.coverage,provenance:dataset.provenance};
}
export function optimize(dataset,{features,folds,holdout_start,evaluated_at,seed=1,trials=30,min_samples=10,train_start=null,holdout_end=null,embargo_seconds=0}) {
  if (!Number.isSafeInteger(seed)||!Number.isSafeInteger(trials)||trials<1||trials>200||!Number.isSafeInteger(min_samples)||min_samples<1||!Array.isArray(folds)||!folds.length||folds.length>10||!finite(holdout_start)||holdout_start>=evaluated_at) throw new Error('Invalid search settings');
  let prior=-Infinity; for(const f of folds) {if (!finite(f.start)||!finite(f.end)||f.start>=f.end||f.start<prior||f.end>holdout_start) throw new Error('Folds must be ordered, non-overlapping and end by holdout');prior=f.end;}
  if(train_start!==null&&(!finite(train_start)||train_start>=folds[0].start))throw new Error('Invalid training start');
  if(holdout_end!==null&&(!finite(holdout_end)||holdout_end<=holdout_start||holdout_end>evaluated_at))throw new Error('Invalid holdout end');
  if(!Number.isSafeInteger(embargo_seconds)||embargo_seconds<0||!folds.every(f=>finite(f.start-embargo_seconds))||!finite(holdout_start-embargo_seconds))throw new Error('Invalid embargo');
  const p=prepare(dataset,features,evaluated_at); let state=seed>>>0; const rand=()=>{state=(Math.imul(state,1664525)+1013904223)>>>0;return state/4294967296;};
  const makeRule=(spec,train)=>spec.map(c=>{const xs=train.map(r=>r.values[c.id]).filter(finite);return {id:c.id,op:c.op,value:xs.length?quantile(xs,c.q):null};});
  const candidates=[];
  for(let i=0;i<trials;i++) {const pool=[...features], count=pool.length>1&&rand()<0.5?2:1, spec=[];for(let j=0;j<count;j++){const n=Math.floor(rand()*pool.length);const f=pool.splice(n,1)[0];spec.push({id:featureKey(f),op:rand()<0.5?'>':'<=',q:[0.2,0.35,0.5,0.65,0.8][Math.floor(rand()*5)]});}
    const foldsResult=folds.map(f=>{const train=p.rows.filter(r=>(train_start===null||r.at>=train_start)&&r.at<f.start&&r.outcome_at<f.start-embargo_seconds), validation=p.rows.filter(r=>r.at>=f.start&&r.at<f.end&&r.outcome_at<f.end), rule=makeRule(spec,train);return {start:f.start,end:f.end,rule,validation:train.length>=min_samples&&rule.every(c=>finite(c.value))?stats(validation,rule):{samples:0,mean:null,positive_rate:null}};});
    const usable=foldsResult.every(f=>f.validation.samples>=min_samples); candidates.push({spec,folds:foldsResult,score:usable?avg(foldsResult.map(f=>f.validation.mean)):null}); }
  const ranked=candidates.filter(c=>c.score!==null).sort((a,b)=>b.score-a.score);const selected=ranked[0]; const train=p.rows.filter(r=>(train_start===null||r.at>=train_start)&&r.at<holdout_start&&r.outcome_at<holdout_start-embargo_seconds), holdout=p.rows.filter(r=>r.at>=holdout_start&&(holdout_end===null||(r.at<holdout_end&&r.outcome_end<holdout_end)));const rule=selected?makeRule(selected.spec,train):null;
  return {schema:'research-optimization/v1',product:dataset.product,status:rule?'exploratory':'insufficient_data',settings:{features,folds,holdout_start,evaluated_at,seed,trials,min_samples,...(train_start!==null?{train_start}:{}),...(holdout_end!==null?{holdout_end}:{}),...(embargo_seconds?{embargo_seconds}:{})},selection:rule?{rule,fold_mean:selected.score,folds:selected.folds,train:stats(train,rule),holdout:stats(holdout,rule)}:null,candidates:ranked.slice(0,10).map(c=>{const candidateRule=makeRule(c.spec,train);return {rule:candidateRule,search_spec:c.spec,folds:c.folds,fold_mean:c.score,train:stats(train,candidateRule)};}),eligible_candidates:ranked.length,coverage:p.coverage,outcome:dataset.outcome,costs:dataset.costs,provenance:dataset.provenance,note:'Seeded threshold search; scores are mean fold outcomes, not random forests. Thresholds are fitted separately in each fold and refitted on all eligible pre-holdout training data. Repeated holdout inspection is exploratory.'};
}
