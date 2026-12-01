import {randomUUID} from 'node:crypto';
import {handleMcpMessage} from '../core/mcp-rpc.mjs';

// Results land as they finish. The journal preserves that order across controller replay.
export async function* executeCalls(calls,allowed,emit,signal,sourceCalls,{labels,concurrentReads,journal}){
  const together=name=>concurrentReads.has(name)||Boolean(sourceCalls?.isSource(name));
  for(let index=0;index<calls.length;){
    signal?.throwIfAborted();
    const first=index,batch=[calls[index++]];
    if(together(batch[0]?.function?.name))while(index<calls.length&&together(calls[index]?.function?.name))batch.push(calls[index++]);
    const items=batch.map((call,i)=>({call,order:first+i}));
    const run=async({call,order})=>{
      const name=call?.function?.name,originalArgs=call?.function?.arguments||{},{max_output_bytes:requestedBudget,...args}=originalArgs,progressId=randomUUID();
      const label=(labels[name]||String(name||'Research tool').replaceAll('_',' '))+(typeof args?.product==='string'&&/^[a-z0-9_]{1,40}$/.test(args.product)?` · ${({trenches:'Trenches',pinechart:'Pinechart',thelma:'THELMA',ironflow_hip4:'Ironflow HIP-4',polymarket:'Polymarket'})[args.product]||args.product.replaceAll('_',' ')}`:'');
      emit({type:'step',text:labels[name]||`Using ${String(name||'unknown tool').replaceAll('_',' ')}`});emit({type:'tool_progress',id:progressId,label,status:'running',tool:name});
      const started=performance.now(),invoke=()=>handleMcpMessage({jsonrpc:'2.0',id:1,method:'tools/call',params:{name,arguments:args}},{tools:allowed,serverInfo:{name:'local-research',version:'1'}});
      const raw=sourceCalls?await sourceCalls.call(name,args,invoke):await invoke();
      const result=raw?.error instanceof Error?{...raw,error:{message:String(raw.error.message),name:raw.error.name,...(raw.error.code?{code:String(raw.error.code)}:{})}}:raw;
      return {name,args,requestedBudget:requestedBudget??null,progressId,label,result,duration:performance.now()-started,order};
    };
    if(journal){for await(const {value} of journal.batch(items,run))yield value;}
    else{
      const pending=new Map(items.map((item,i)=>[i,run(item).then(value=>[i,value])]));
      while(pending.size){const [i,value]=await Promise.race(pending.values());pending.delete(i);yield value;}
    }
  }
}
