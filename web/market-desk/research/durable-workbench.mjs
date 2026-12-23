import {evidenceHandle} from '../../research/core/evidence-store.mjs';
import {checkUiState} from '../../research/core/json-runtime/ui-state.mjs';

export function toolEvidenceId(row,evidence){
  if(!row?.name||!row.payload)return null;
  const id=evidenceHandle(row.name,row.args,JSON.stringify(row.payload));
  return evidence?.has(id)?id:null;
}

// View edits are context, not new market observations. Recalculations retain a normal tool row as well.
export function createDurableWorkbench({run,chatMemory,evidence,activeIds=new Set()}){
  return async input=>{
    if(input.action==='describe')return run(input);
    chatMemory.recover(input.thread_id,{limit:1});
    if(activeIds.has(input.thread_id))throw Error('Wait for the current research response to finish.');
    const memory=chatMemory.open(input.thread_id);
    const retained=memory.log.some(row=>{if(row.kind!=='tool')return false;try{return toolEvidenceId(JSON.parse(row.text),evidence)===input.evidence_id}catch{return false}});
    if(!retained)throw Error('This evidence is not recorded in this conversation.');
    if(input.action==='save_scenario'){
      const scenario=checkUiState({items:[{kind:'study',scenario:input.scenario}]})?.items[0]?.scenario;
      if(!scenario)throw Error('Invalid study settings.');
      const record=evidence.get(input.evidence_id);
      if(scenario.kind==='volatility_forecast'&&(record.payload?.kind!=='vlab_volatility'||!record.payload.forecast?.horizon_days?.includes(scenario.horizon)))throw Error('The selected horizon is not in the saved forecast.');
      memory.append([{kind:'context',text:JSON.stringify({schema:'research_workbench/v1',evidence_id:input.evidence_id,scenario})}]);
      return {journaled:true,evidence_id:input.evidence_id,scenario};
    }
    const result=await run(input);
    memory.append([
      {kind:'tool',text:JSON.stringify({name:result.tool,args:result.args,payload:result.data})},
      {kind:'context',text:JSON.stringify({schema:'research_workbench/v1',previous_evidence_id:input.evidence_id,evidence_id:result.evidence_id})},
    ]);
    return {...result,journaled:true};
  };
}

export function restoreWorkbenchEvents(turns,rows){
  const find=(id,before)=>{let found;for(const turn of turns)for(const event of turn.events)if(event.evidence_id===id&&event.journal_message_id<before&&(!found||event.journal_message_id>found.event.journal_message_id))found={turn,event};return found};
  for(const row of rows){
    if(row.kind!=='context')continue;
    let state;try{state=JSON.parse(row.text)}catch{continue}
    if(state.schema!=='research_workbench/v1')continue;
    const current=find(state.evidence_id,row.i);if(!current)continue;
    if(state.scenario){current.event.scenario=state.scenario;continue}
    const previous=find(state.previous_evidence_id,current.event.journal_message_id);if(!previous)continue;
    previous.event.superseded_by=state.evidence_id;current.event.workbench=true;
    if(previous.turn!==current.turn){current.turn.events.splice(current.turn.events.indexOf(current.event),1);previous.turn.events.push(current.event)}
    for(const event of previous.turn.events)if(event.type==='answer')event.workbench_original=true;
  }
}
