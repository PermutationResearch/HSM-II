// Scripted protocol peer. This is copied to an executable fixture; it never contacts a model.
export function childProvider(){
 const {appendFileSync,existsSync,readFileSync}=require('node:fs'),{join}=require('node:path'),readline=require('node:readline');
 readline.createInterface({input:process.stdin}).on('line',async line=>{
  const message=JSON.parse(line),send=value=>console.log(JSON.stringify(value));
  if(message.id===1)send({id:1,result:{}});
  else if(message.id===2)send({id:2,result:{thread:{id:'fixture'},model:'fixed-child-fixture'}});
  else if(message.id===3){
   const text=message.params.input[0].text,input=JSON.parse(text.slice(text.lastIndexOf('\n\n')+2)),question=input.messages.findLast(m=>m.role==='user')?.content??'',tools=input.messages.filter(m=>m.role==='tool');
   const child=question.startsWith('Child evidence:'),wake=question.startsWith('Background task task_'),parent=question.startsWith('Delegate an ETH');
   const reflection=input.messages.some(m=>String(m.content).startsWith('Write a structured reflection'));
   const kind=child?'child':parent||wake?'parent':reflection?'reflection':'memory',tokens=child?100:parent||wake?200:30;
   const task=/task_[0-9a-f]{12}/.exec(text)?.[0];
   let answer;
   if(child)answer=tools.length?{content:'The retained child evidence is available.',tool_calls:[]}:{content:'',tool_calls:[{name:'get_polymarket_book',arguments_json:JSON.stringify({token_id:/token (\d+)/.exec(question)?.[1]??'123'})}]};
   else if(parent&&process.env.RESEARCH_QUEUE_FIXTURE==='1'&&tools.length===0)answer={content:'',tool_calls:Array.from({length:4},(_,i)=>({name:'start_async_task',arguments_json:JSON.stringify({kind:'agent',brief:'Child evidence: read token '+(123+i)+', slot '+i+'.'})}))};
   else if(parent&&process.env.RESEARCH_QUEUE_FIXTURE==='1'&&tools.length===4){
    const source=join(process.env.MARKET_DESK_HOME,'source-calls.ndjson');
    for(let i=0;i<1000;i++){if(existsSync(source)&&readFileSync(source,'utf8').split('\n').filter(l=>l.includes('dispatch')).length===4)break;await new Promise(r=>setTimeout(r,5));}
    answer={content:'',tool_calls:[{name:'start_async_task',arguments_json:JSON.stringify({kind:'agent',brief:'Child evidence: fifth queued read of token 127.'})}]};
   }
   else if(parent||wake)answer=tools.length>=(wake?1:2)?{content:'The child result is retained.',tool_calls:[]}:{content:'',tool_calls:[tools.length||wake?{name:'check_async_task',arguments_json:JSON.stringify({task_id:task,wait_seconds:30})}:{name:'start_async_task',arguments_json:JSON.stringify({kind:'agent',brief:'Child evidence: read the Polymarket book for token 123.'})}]};
   else answer={content:reflection?JSON.stringify({happened:'The retained child evidence was reviewed.',why:'The source receipt was preserved.',next:'Review the recorded receipt.'}):'Conversation summary retained.',tool_calls:[]};
   appendFileSync(join(process.env.MARKET_DESK_HOME,'provider-calls.ndjson'),JSON.stringify({kind,input_tokens:tokens,output_tokens:10})+'\n');
   send({method:'thread/tokenUsage/updated',params:{tokenUsage:{last:{inputTokens:tokens,cachedInputTokens:20,outputTokens:10},modelContextWindow:100000}}});
   send({method:'item/agentMessage/delta',params:{delta:JSON.stringify(answer)}});
   send({method:'turn/completed',params:{turn:{status:'completed'}}});
  }
 });
}
