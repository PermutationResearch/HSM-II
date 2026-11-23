const FIELDS=['input_tokens','cached_input_tokens','cache_write_input_tokens','output_tokens'];
export function sessionUsageRows(db,id){
 const turns=db.prepare('WITH RECURSIVE related(id) AS (SELECT id FROM session_turns WHERE id=? UNION ALL SELECT t.id FROM session_turns t JOIN related r ON t.parent_turn_id=r.id) SELECT t.id,t.status,t.parent_turn_id,t.task_id FROM session_turns t JOIN related r ON r.id=t.id').all(id);
 return {turns,steps:turns.flatMap(t=>db.prepare("SELECT turn_id,key,kind,status,value FROM session_steps WHERE turn_id=? AND kind LIKE 'model:%' ORDER BY rank").all(t.id))};
}
// Null remains unknown. A subtotal of known calls is not represented as the total.
export function sessionUsage({turns,steps}){
 const seen=new Set(),calls=[];
 for(const step of steps){
  const records=step.status==='done'?JSON.parse(step.value)?.records:null;
  for(const [index,record] of (records?.length?records:[{ok:null,status:'unknown',kind:step.kind?.replace(/^model:/,'')}]).entries()){
   const id=record.call_id??step.turn_id+':'+step.key+':'+index;
   if(seen.has(id))continue;seen.add(id);calls.push({...record,kind:record.kind??step.kind?.replace(/^model:/,''),...(record.kind==null?{kind_inferred:true}:{}),call_id:id,turn_id:step.turn_id});
  }
 }
 const pending=turns.filter(t=>['queued','running'].includes(t.status)||steps.some(s=>s.turn_id===t.id&&s.status==='pending')).map(t=>t.id),settled=turns.length>0&&!pending.length,totals={},known={},missing={};
 for(const field of FIELDS){known[field]=calls.reduce((n,c)=>n+(Number.isFinite(c[field])?c[field]:0),0);missing[field]=calls.filter(c=>!Number.isFinite(c[field])).length;totals[field]=!settled||missing[field]?null:known[field];}
 return {schema:'research-session-usage/v1',turns,calls,settled,pending_turn_ids:pending,totals,known_subtotals:known,unknown_call_counts:missing,scope:'Recorded research model calls across this parent and its children, including recorded retries. Totals stay unknown while any related turn is unfinished or the provider did not report that field.'};
}
