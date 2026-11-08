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
 // A failed turn says why: the provider's error notice (here a usage limit) reaches the person instead of a bare failure.
 const failing=join(dir,'failing');
 await writeFile(failing,`#!/usr/bin/env node
let buf='';process.stdin.on('data',c=>{buf+=c;let i;while((i=buf.indexOf('\\n'))>=0){const m=JSON.parse(buf.slice(0,i));buf=buf.slice(i+1);if(m.id===1)console.log(JSON.stringify({id:1,result:{}}));if(m.id===2)console.log(JSON.stringify({id:2,result:{thread:{id:'thread'}}}));if(m.id===3){console.log(JSON.stringify({method:'error',params:{error:{message:'You have hit your usage limit. Try again at Nov 12th.'}}}));console.log(JSON.stringify({method:'turn/completed',params:{turn:{status:'failed'}}}));}}});
`);await chmod(failing,0o755);
 await assert.rejects(codexStreamingModelCall({messages:[],tools:[]},{command:failing,onDelta(){},onUsage(){}}),/Codex turn did not complete: You have hit your usage limit\. Try again at Nov 12th\./);
 // Claude sometimes calls a listed research tool as its own; that call is returned as the tool request it meant.
 const direct=join(dir,'direct');
 await writeFile(direct,`#!/usr/bin/env node
process.stdin.resume();process.stdin.on('end',()=>{const out=e=>console.log(JSON.stringify({type:'stream_event',event:e}));out({type:'content_block_start',index:0,content_block:{type:'tool_use',name:'search_kalshi',input:{}}});out({type:'content_block_delta',index:0,delta:{type:'input_json_delta',partial_json:'{"query":"KXFED'}});out({type:'content_block_delta',index:0,delta:{type:'input_json_delta',partial_json:'DECISION"}'}});out({type:'content_block_stop',index:0});setTimeout(()=>{},5000)});
`);await chmod(direct,0o755);
 const asked=await claudeStreamingModelCall({messages:[],tools:[{name:'search_kalshi'}]},{command:direct,onDelta(){},onUsage(){}});
 assert.deepEqual(asked,{content:'',tool_calls:[{function:{name:'search_kalshi',arguments:{query:'KXFEDDECISION'}}}]});
 // Or it puts one call at the top of its structured reply instead of inside tool_calls.
 const flat=join(dir,'flat');
 await writeFile(flat,`#!/usr/bin/env node
process.stdin.resume();process.stdin.on('end',()=>{console.log(JSON.stringify({type:'assistant',message:{content:[{type:'tool_use',name:'StructuredOutput',input:{name:'search_kalshi',arguments_json:'{"query":"KXFED"}'}}]}}));setTimeout(()=>{},5000)});
`);await chmod(flat,0o755);
 assert.deepEqual(await claudeStreamingModelCall({messages:[],tools:[{name:'search_kalshi'}]},{command:flat,onDelta(){},onUsage(){}}),{content:'',tool_calls:[{function:{name:'search_kalshi',arguments:{query:'KXFED'}}}]});
 // A tool that was not offered is not turned into a request.
 await assert.rejects(claudeStreamingModelCall({messages:[],tools:[{name:'other_tool'}]},{command:direct,onDelta(){},onUsage(){}}),/Claude request failed|timed out|invalid/);
 // A second ChatGPT account runs the same Codex with its own login folder.
 const homeBin=join(dir,'home');
 await writeFile(homeBin,`#!/usr/bin/env node
let buf='';process.stdin.on('data',c=>{buf+=c;let i;while((i=buf.indexOf('\\n'))>=0){const m=JSON.parse(buf.slice(0,i));buf=buf.slice(i+1);if(m.id===1)console.log(JSON.stringify({id:1,result:{}}));if(m.id===2)console.log(JSON.stringify({id:2,result:{thread:{id:'thread'}}}));if(m.id===3){console.log(JSON.stringify({method:'item/agentMessage/delta',params:{delta:JSON.stringify({content:String(process.env.CODEX_HOME),tool_calls:[]})}}));console.log(JSON.stringify({method:'turn/completed',params:{turn:{status:'completed'}}}));}}});
`);await chmod(homeBin,0o755);
 assert.equal((await codexStreamingModelCall({messages:[],tools:[]},{command:homeBin,codexHome:'/tmp/second-codex',onDelta(){},onUsage(){}})).content,'/tmp/second-codex');
 console.log('Codex and Claude streaming: incremental events and final schema passed');
} finally {await rm(dir,{recursive:true,force:true})}
