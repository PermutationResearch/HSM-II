import assert from 'node:assert/strict';
import {mkdtemp,writeFile,chmod,rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {codexStreamingModelCall,claudeStreamingModelCall} from '../research/streaming-models.mjs';
const dir=await mkdtemp(join(tmpdir(),'research-stream-test-'));
try {
 const bin=join(dir,'provider');
 await writeFile(bin,`#!/usr/bin/env node
const result={content:'hello',tool_calls:[]};
if(process.argv.includes('app-server')){
 let buf='';process.stdin.on('data',c=>{buf+=c;let i;while((i=buf.indexOf('\\n'))>=0){const line=buf.slice(0,i);buf=buf.slice(i+1);const m=JSON.parse(line);if(m.id===1)console.log(JSON.stringify({id:1,result:{}}));if(m.id===2)console.log(JSON.stringify({id:2,result:{thread:{id:'thread'}}}));if(m.id===3){console.log(JSON.stringify({method:'thread/tokenUsage/updated',params:{tokenUsage:{last:{inputTokens:120,outputTokens:5},modelContextWindow:1000}}}));const t=JSON.stringify(result);for(const d of [t.slice(0,10),t.slice(10)])console.log(JSON.stringify({method:'item/agentMessage/delta',params:{delta:d}}));console.log(JSON.stringify({method:'turn/completed',params:{turn:{status:'completed'}}}));}}});
}else{process.stdin.resume();process.stdin.on('end',()=>{console.log(JSON.stringify({type:'stream_event',event:{type:'content_block_start',index:0,content_block:{type:'tool_use',name:'StructuredOutput'}}}));const value=JSON.stringify(result);for(const partial_json of [value.slice(0,10),value.slice(10)])console.log(JSON.stringify({type:'stream_event',event:{type:'content_block_delta',index:0,delta:{type:'input_json_delta',partial_json}}}));console.log(JSON.stringify({type:'result',structured_output:result,usage:{input_tokens:88,output_tokens:4}}));});}
`);await chmod(bin,0o755);
 for(const [name,call] of [['Codex',codexStreamingModelCall],['Claude',claudeStreamingModelCall]]) {const deltas=[],usage=[];const response=await call({messages:[],tools:[]},{command:bin,onDelta:x=>deltas.push(x),onUsage:x=>usage.push(x)});assert.equal(response.content,'hello');assert.ok(deltas.length>=2,`${name} forwards individual deltas`);assert.equal(usage[0].input_tokens,name==='Codex'?120:88,`${name} reports measured input tokens`)}
 console.log('Codex and Claude streaming: incremental events and final schema passed');
} finally {await rm(dir,{recursive:true,force:true})}
