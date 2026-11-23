import {createHash} from 'node:crypto';
import {assertContract,evidenceRecordSchema,sessionWritebackSchema,answerEnvelopeSchema,FINAL_STATUSES,STOP_REASONS} from '../schemas/source-truth.mjs';
const sha=text=>createHash('sha256').update(text).digest('hex');

export function assertWriteback(receipt){
 assertContract(sessionWritebackSchema,receipt);
 const {id,...body}=receipt;if(id!=='wb_'+sha(JSON.stringify(body)))throw Error('Write-back content hash differs');
 if(receipt.session.kind==='research_turn'&&!FINAL_STATUSES.includes(receipt.status))throw Error('Research write-back needs a terminal status');
 if(receipt.unresolved.length&&receipt.status==='finished')throw Error('Unresolved output cannot be certified as written back');
 for(const output of receipt.outputs){
  if(output.authority==='repo'&&!output.commit)throw Error('Repository output needs a commit');
  if(output.kind==='case_draft'&&output.path.replaceAll('\\','/').endsWith('/eval/product-cases.mjs'))throw Error('Canonical eval cases are owner-controlled, not an agent draft');
 }
 return receipt;
}

export function createWriteback({session,status,stopReason,createdAt,referenceIds=[],proposals=[],evidence,resolveProposal=null,noOutputReason=null}){
 const outputs=[],unresolved=[],seen=new Set(),pending=[...referenceIds];
 for(let i=0;i<pending.length;i++){
  const id=pending[i];if(seen.has(id))continue;seen.add(id);
  try{
   const record=assertContract(evidenceRecordSchema,evidence.get(id));
   const digest=sha(record.tool+'\n'+JSON.stringify(record.args)+'\n'+JSON.stringify(record.payload));
   if(record.id!==id||id!=='ev_'+digest.slice(0,16))throw Error('Evidence content address differs');
   outputs.push({kind:'evidence',authority:'sqlite',store:'evidence.sqlite',id,tool:record.tool,sha256:digest,review_state:'untrusted_evidence'});
   const payload=record.tool==='run_code'?record.payload:record.tool==='durable_tool_result'&&record.payload?.name==='run_code'?record.payload.result?.result?.structuredContent:null;
   if(payload?.kind==='code_run')for(const receipt of payload.receipts??[])if(receipt.evidence_id)pending.push(receipt.evidence_id);
  }catch(error){unresolved.push({reference:String(id),error:String(error.message)});}
 }
 for(const proposal of proposals){try{if(!resolveProposal)throw Error('No repository/review artifact resolver');outputs.push(resolveProposal(proposal));}catch(error){unresolved.push({reference:String(proposal.path??proposal.commit??'proposal'),error:String(error.message)});}}
 if(unresolved.length&&status==='finished'){status='blocked';stopReason='blocked';}
 const reason=outputs.length?null:noOutputReason??{
  code:unresolved.length?'unresolved_output':status==='finished'?'conversation_only':status,
  detail:unresolved.length?'No output reference could be verified.':status==='finished'?'This turn produced a conversational reply without retaining new evidence or proposing an artifact.':'The session ended as '+status+' before a verified output was retained.'
 };
 const body={schema:'research-session-writeback/v1',session,status,stop_reason:stopReason,created_at:createdAt,outputs,no_output_reason:reason,unresolved};
 return assertWriteback({id:'wb_'+sha(JSON.stringify(body)),...body});
}

export function completionEnvelope(receipt){
 assertWriteback(receipt);
 const reason=STOP_REASONS.includes(receipt.stop_reason)?receipt.stop_reason:receipt.status==='finished'?'answered':receipt.status==='blocked'?'blocked':receipt.status==='unknown'?'unknown':receipt.status==='cancelled'?'cancelled':'error';
 return assertContract(answerEnvelopeSchema,{schema:'research-answer-envelope/v1',type:'done',turn_id:receipt.session.id,status:receipt.status,stop_reason:reason,writeback_id:receipt.id});
}
