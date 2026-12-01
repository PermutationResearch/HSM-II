// Reporting only: the owner-controlled cases and the correctness grader are unchanged.
import {DatabaseSync} from 'node:sqlite';
import {existsSync} from 'node:fs';
import {join} from 'node:path';
import {sessionUsage,sessionUsageRows} from '../../research/memory/session-usage.mjs';
import {PRODUCTS,scorecards} from '../../research/learning/product-score.mjs';

export function readSessionCost({home,threadId,turnId=null}){
 const path=join(home,'sessions.sqlite');if(!existsSync(path))return {available:false,reason:'No durable session journal'};
 let db;try{
  db=new DatabaseSync(path,{readOnly:true});
  const row=turnId?db.prepare('SELECT id FROM session_turns WHERE id=? AND session_id=?').get(turnId,threadId):db.prepare('SELECT id FROM session_turns WHERE session_id=? AND parent_turn_id IS NULL ORDER BY rowid DESC LIMIT 1').get(threadId);
  if(!row)return {available:false,reason:'No matching durable turn in this conversation'};
  return {available:true,turn_id:row.id,...sessionUsage(sessionUsageRows(db,row.id))};
 }catch(error){return {available:false,reason:String(error.message).slice(0,300)}}finally{db?.close()}
}

export async function settleSessionCost(request,{ms=60000,read=readSessionCost,now=()=>performance.now(),sleep=ms=>new Promise(r=>setTimeout(r,ms))}={}){
 if(!Number.isSafeInteger(ms)||ms<0)throw Error('Session settlement budget must be a nonnegative integer');
 const start=now();while(true){const result=read(request);if(!result.available||result.settled||now()-start>=ms)return result;await sleep(Math.min(250,ms-(now()-start)))}
}

export function withSessionCost(grade,usage){
 const base={...grade,trace_tokens:grade.tokens,session_usage:usage,token_scope:'Parent and every child, recorded retries, reflection and handoff; unfinished or provider-unreported totals stay unknown.'};
 if(!usage?.available)return {...base,tokens:null};
 const calls=usage.calls,repairs=calls.filter(c=>c.kind==='repair'),kindsKnown=calls.every(c=>typeof c.kind==='string'&&!c.kind_inferred&&c.status!=='unknown'),countKnown=usage.settled&&kindsKnown;
 const repairInput=countKnown&&repairs.every(c=>Number.isFinite(c.input_tokens))?repairs.reduce((n,c)=>n+c.input_tokens,0):null;
 const steps=calls.filter(c=>c.kind==='step'),models=[...new Map(steps.filter(c=>c.provider&&c.model).map(c=>[JSON.stringify([c.provider,c.model]),{provider:c.provider,model:c.model}])).values()];
 return {...base,step_models:models,model_metadata_missing:!steps.length||steps.some(c=>!c.provider||!c.model),tokens:{calls:countKnown?calls.length:null,input:usage.totals.input_tokens,cached:usage.totals.cached_input_tokens,cache_write:usage.totals.cache_write_input_tokens,output:usage.totals.output_tokens,repair_calls:countKnown?repairs.length:null,repair_input:repairInput}};
}

// Keep quality judgments intact. Cost includes every attempt, including void provider failures, so retries cannot
// disappear from tokens per correct answer. A known subtotal is never substituted for an unknown total.
export function sessionCostScorecards(results){
 const cards=scorecards(results);
 for(const product of PRODUCTS){
  const all=results.filter(r=>r.product===product),known=all.filter(r=>Number.isFinite(r.tokens?.input)),complete=all.length>0&&known.length===all.length;
  const sum=known.reduce((n,r)=>n+r.tokens.input,0),repairsKnown=all.every(r=>Number.isFinite(r.tokens?.repair_calls));
  const subtotal=all.reduce((n,r)=>n+(r.session_usage?.known_subtotals?.input_tokens??r.tokens?.input??0),0);
  Object.assign(cards[product],{input_tokens:complete?sum:null,input_per_correct:complete&&cards[product].correct?Math.round(sum/cards[product].correct):null,known_input_tokens:subtotal,unknown_cost_runs:all.length-known.length,cost_attempts:all.length,repair_calls:all.length&&repairsKnown?all.reduce((n,r)=>n+r.tokens.repair_calls,0):null,cost_scope:'All attempts, including voids; parent and child sessions, with recorded retries.'});
 }
 return cards;
}
export function sessionCostRanges(repeats){
 const cards=repeats.map(sessionCostScorecards);
 return Object.fromEntries(PRODUCTS.map(product=>{
  const range=key=>{const values=cards.map(c=>c[product][key]),known=values.filter(Number.isFinite);return known.length===values.length&&known.length?{values,min:Math.min(...known),max:Math.max(...known)}:null};
  return [product,{accuracy:range('accuracy'),input_per_correct:range('input_per_correct'),void:cards.map(c=>c[product].void),unknown_cost_runs:cards.map(c=>c[product].unknown_cost_runs)}];
 }));
}
export function sessionCostControls(repeats){
 const rows=repeats.flat(),incomplete=rows.filter(r=>!r.session_usage?.available||!r.session_usage.settled||!Number.isFinite(r.tokens?.input));
 return {consistent:rows.length>0&&!incomplete.length,incomplete_runs:incomplete.map(r=>({id:r.id,thread_id:r.thread_id??null,pending_turn_ids:r.session_usage?.pending_turn_ids??[],reason:r.session_usage?.reason??(!r.session_usage?.settled?'Related session still unfinished':'Provider input usage unavailable')})),scope:'Input tokens from every attempt and related child, including retries; no parent-only trace fallback.'};
}
