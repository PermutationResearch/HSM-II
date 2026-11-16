import {createHash} from 'node:crypto';
import {ReplayStopped} from '../../research/memory/session-journal.mjs';

export const childToolSignature=tool=>createHash('sha256').update(JSON.stringify({name:tool.name,description:tool.description,inputSchema:tool.inputSchema,annotations:tool.annotations})).digest('hex');

// The task registry owns concurrency/cancellation; the session journal owns controller replay.
export function createChildSessions({store,service,tasks,evidence,runChild}){
 const progress=new Map(),controllers=new Set();
 function decoded(row){
  if(row.status!=='finished')throw new ReplayStopped('Child session '+row.status+': '+(row.error??'no completed result'),row.status==='blocked'?'blocked':'unknown');
  const result=store.result(row.id,'child-result');
  if(result?.schema!=='research-child-result/v1'||typeof result.answer!=='string'||!Array.isArray(result.receipts))throw new ReplayStopped('Child result receipt is unavailable','blocked');
  const calls=result.receipts.map(receipt=>{
   const saved=evidence.get(receipt.evidence_id);
   if(saved.tool!==receipt.tool||JSON.stringify(saved.args)!==JSON.stringify(receipt.args))throw new ReplayStopped('Child evidence identity differs','blocked');
   return {tool:saved.tool,args:saved.args,payload:saved.payload};
  });
  return {answer:result.answer,calls};
 }
 async function execute(row,signal){
  const cancel=()=>service.cancel(row.id,row.session_id);
  if(signal?.aborted)cancel();else signal?.addEventListener('abort',cancel,{once:true});
  try{return decoded(await service.execute(row.id));}finally{signal?.removeEventListener('abort',cancel);}
 }
 async function start({parentId,threadId,taskId,brief,tools,provider,policy,parentQuestion,parentRoutingQuestion=parentQuestion,signal,onProgress=()=>{}}){
  const parent=store.get(parentId);if(!parent||parent.session_id!==threadId)throw Error('Child parent identity differs');
  const body={session_type:'child',thread_id:threadId+':'+taskId,parent_thread_id:threadId,task_id:taskId,parent_question:parentQuestion,parent_routing_question:parentRoutingQuestion,brief,provider,policy,tools:tools.map(t=>({name:t.name,sha256:childToolSignature(t)}))};
  const row=store.enqueue({sessionId:body.thread_id,messageId:'child:'+taskId,body,identity:parent.identity,parentId,taskId,product:'research-child'});
  progress.set(row.id,onProgress);
  try{return await execute(row,signal);}finally{progress.delete(row.id);}
 }
 async function run(body,res,journal){
  const controller=new AbortController();controllers.add(controller);
  res.once('close',()=>controller.abort());
  const emit=event=>{
   const report=progress.get(journal.id);
   if(event.type==='tool_progress'&&event.status==='running')report?.(String(event.label||event.tool||''));
   else if(event.type==='step')report?.(String(event.text||''));
   else if(event.type==='answer_preview')report?.('Writing: '+String(event.text||'').replace(/\uE000/g,'…').replace(/\*\*|__|\u0060/g,'').replace(/\s+/g,' ').slice(-140));
   res.write(JSON.stringify(event)+'\n');
  };
  try{
   res.writeHead(200);
   const result=await runChild(body,journal,{signal:controller.signal,emit});
   journal.value('child-result',()=>({schema:'research-child-result/v1',answer:result.answer,receipts:result.receipts}));
   res.end(JSON.stringify({type:'done'})+'\n');
  }finally{controllers.delete(controller);}
 }
 function recover(){
  for(const row of store.children()){
   const task=tasks.get(row.task_id);
   if(!task||task.kind!=='agent'||task.thread_id!==row.body.parent_thread_id)continue;
   if(['cancelled','superseded'].includes(task.status)){service.cancel(row.id,row.session_id);continue;}
   if(task.status!=='lost')continue;
   const controller=new AbortController();
   // Rebind the persisted task before its result is read, so report-back cannot misclassify it as lost.
   const promise=Promise.resolve().then(()=>execute(row,controller.signal)).then(result=>({kind:'agent_answer',answer:result.answer,brief:row.body.brief,sources:result.calls.map(c=>({tool:c.tool,args:c.args,result:c.payload}))}));
   tasks.restoreAgent({id:task.id,promise,evidence,controller});
  }
 }
 return {start,run,recover,stop:()=>{for(const controller of controllers)controller.abort();}};
}
