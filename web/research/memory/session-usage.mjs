const FIELDS=['input_tokens','cached_input_tokens','cache_write_input_tokens','output_tokens'];
// Null remains unknown. A subtotal of known calls is not represented as the total.
export function sessionUsage({turns,steps}){
 const seen=new Set(),calls=[];
 for(const step of steps){
  const records=step.status==='done'?JSON.parse(step.value)?.records:null;
  for(const [index,record] of (records?.length?records:[{ok:null,status:'unknown'}]).entries()){
   const id=record.call_id??step.turn_id+':'+step.key+':'+index;
   if(seen.has(id))continue;seen.add(id);calls.push({...record,call_id:id,turn_id:step.turn_id});
  }
 }
 const totals={},known={},missing={};
 for(const field of FIELDS){known[field]=calls.reduce((n,c)=>n+(Number.isFinite(c[field])?c[field]:0),0);missing[field]=calls.filter(c=>!Number.isFinite(c[field])).length;totals[field]=missing[field]?null:known[field];}
 return {schema:'research-session-usage/v1',turns,calls,totals,known_subtotals:known,unknown_call_counts:missing,scope:'Recorded research model calls across this parent and its children, including recorded retries; provider-unreported usage stays unknown.'};
}
