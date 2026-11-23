import {meterModelCall} from '../latency/model-calls.mjs';
import {AsyncLocalStorage} from 'node:async_hooks';

// Usage belongs to the physical call. Replaying its receipt does not charge it again.
export function journalModelCall(call,{journal,record,provider}){
  if(!journal)return meterModelCall(call,{record,provider});
  const recording=new AsyncLocalStorage();
  const measured=meterModelCall(call,{provider,record:r=>{const context=recording.getStore();context.records.push({...r,call_id:context.id});}});
  return async(input,options={})=>{
    options={...options,kind:options.kind??'step'};
    const key=journal.nextKey(`model:${options.kind}`);
    let fresh=false;
    const saved=await journal.call(`model:${options.kind??'step'}`,{input,effort:options.effort??null,tag:options.tag??null},async()=>{
      fresh=true;const records=[],stream=[];let characters=0;
      const observe={...options,onDelta:delta=>{characters+=delta.length;if(characters<=100000)stream.push({delta});options.onDelta?.(delta);},onReset:()=>{stream.push({reset:true});options.onReset?.();}};
      try{return {reply:await recording.run({records,id:`${journal.id}:${key}`},()=>measured(input,observe)),records,stream};}
      catch(e){return {error:{message:String(e.message),name:e.name,code:e.code??null},records,stream};}
    },{key});
    if(!fresh)for(const event of saved.stream??[]){if(event.reset)options.onReset?.();else options.onDelta?.(event.delta);}
    for(const r of saved.records)record(r);
    if(saved.error)throw Object.assign(Error(saved.error.message),{name:saved.error.name,code:saved.error.code});
    return saved.reply;
  };
}
