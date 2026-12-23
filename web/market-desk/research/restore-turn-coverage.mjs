import {turnRemainder} from '../../research/learning/venue-coverage.mjs';

// Reproject old notices from retained receipts without rewriting historical messages.
export function restoreTurnCoverage(turns,evidence){
 for(const turn of turns){
  if(!turn.events.some(e=>e.name==='turn_remainder'))continue;
  const reads=turn.events.filter(e=>e.type==='evidence'&&e.name!=='turn_remainder').map(e=>({tool:e.name,args:e.args,payload:e.data,evidence_id:e.evidence_id}));
  turn.events=turn.events.flatMap(event=>{
   if(event.name!=='turn_remainder')return [event];
   const remainder=turnRemainder({question:turn.question,reads,evidence,reason:event.data?.reason});
   return remainder?[{...event,data:remainder}]:[];
  });
 }
}
