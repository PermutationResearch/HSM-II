import 'node:test'; // Declares the runner these top-level asserts run under, for scripts/ci-suite-inventory.mjs.
import assert from 'node:assert/strict';
import {mkdtemp,writeFile,chmod,realpath,rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {codexStreamingModelCall,claudeStreamingModelCall} from '../models/streaming-models.mjs';
import test from 'node:test';

test('streams provider events and preserves the final response schema', async () => {
const dir=await mkdtemp(join(tmpdir(),'research-stream-test-'));
try {
 const bin=join(dir,'provider');
 await writeFile(bin,`#!/usr/bin/env node
const result={content:'hello from '+process.cwd(),tool_calls:[]};
if(process.argv.includes('app-server')){
 let buf='';process.stdin.on('data',c=>{buf+=c;let i;while((i=buf.indexOf('\\n'))>=0){const line=buf.slice(0,i);buf=buf.slice(i+1);const m=JSON.parse(line);if(m.id===1)console.log(JSON.stringify({id:1,result:{}}));if(m.id===2){result.content+='; thread in '+m.params.cwd;console.log(JSON.stringify({id:2,result:{thread:{id:'thread'}}}));}if(m.id===3){console.log(JSON.stringify({method:'thread/tokenUsage/updated',params:{tokenUsage:{last:{inputTokens:120,outputTokens:5},modelContextWindow:1000}}}));const t=JSON.stringify(result);for(const d of [t.slice(0,10),t.slice(10)])console.log(JSON.stringify({method:'item/agentMessage/delta',params:{delta:d}}));console.log(JSON.stringify({method:'turn/completed',params:{turn:{status:'completed'}}}));}}});
}else{process.stdin.resume();process.stdin.on('end',()=>{console.log(JSON.stringify({type:'stream_event',event:{type:'content_block_start',index:0,content_block:{type:'tool_use',name:'StructuredOutput'}}}));const value=JSON.stringify(result);for(const partial_json of [value.slice(0,10),value.slice(10)])console.log(JSON.stringify({type:'stream_event',event:{type:'content_block_delta',index:0,delta:{type:'input_json_delta',partial_json}}}));console.log(JSON.stringify({type:'result',structured_output:result,usage:{input_tokens:88,output_tokens:4}}));});}
`);await chmod(bin,0o755);
 const expectedCwd = await realpath(tmpdir());
 for (const [name, call] of [['Codex', codexStreamingModelCall], ['Claude', claudeStreamingModelCall]]) {
   const deltas = [], usage = [];
   const response = await call({messages:[],tools:[]}, {command:bin,onDelta:x=>deltas.push(x),onUsage:x=>usage.push(x)});
   const threadCwd = name === 'Codex' ? '; thread in ' + tmpdir() : '';
   assert.equal(response.content, 'hello from ' + expectedCwd + threadCwd);
   assert.ok(deltas.length >= 2, `${name} forwards individual deltas`);
   assert.equal(usage[0].input_tokens, name === 'Codex' ? 120 : 88, `${name} reports measured input tokens`);
 }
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
 // The agent passes tools in OpenAI shape (2026-11-11: the bare {name} shape here hid that recovery never fired).
 const asked=await claudeStreamingModelCall({messages:[],tools:[{type:'function',function:{name:'search_kalshi'}}]},{command:direct,onDelta(){},onUsage(){}});
 assert.deepEqual(asked,{content:'',tool_calls:[{function:{name:'search_kalshi',arguments:{query:'KXFEDDECISION'}}}]});
 // Stopping at that call skips the result event; usage still comes from the streamed message (2026-11-22: 30 of the
 // desk's Claude step calls logged no tokens this way).
 const metered=join(dir,'metered');
 await writeFile(metered,`#!/usr/bin/env node
process.stdin.resume();process.stdin.on('end',()=>{const out=e=>console.log(JSON.stringify({type:'stream_event',event:e}));out({type:'message_start',message:{model:'fixture-claude-model',usage:{input_tokens:5,cache_read_input_tokens:60,cache_creation_input_tokens:20,output_tokens:1}}});out({type:'content_block_start',index:0,content_block:{type:'tool_use',name:'search_kalshi',input:{}}});out({type:'content_block_delta',index:0,delta:{type:'input_json_delta',partial_json:'{"query":"KXFED"}'}});out({type:'content_block_stop',index:0});out({type:'message_delta',delta:{stop_reason:'tool_use'},usage:{output_tokens:42}});out({type:'message_stop'});setTimeout(()=>{},5000)});
`);await chmod(metered,0o755);
 const seen=[],toolCall=await claudeStreamingModelCall({messages:[],tools:[{type:'function',function:{name:'search_kalshi'}}]},{command:metered,onDelta(){},onUsage:u=>seen.push(u)});
 assert.equal(toolCall.tool_calls[0].function.name,'search_kalshi');
 assert.equal(seen.length,1,'a direct tool call reports its usage once');
 assert.deepEqual([seen[0].model,seen[0].input_tokens,seen[0].cached_input_tokens,seen[0].cache_write_input_tokens,seen[0].output_tokens],['fixture-claude-model',85,60,20,42]);
 // Or it puts one call at the top of its structured reply instead of inside tool_calls.
 const flat=join(dir,'flat');
 await writeFile(flat,`#!/usr/bin/env node
process.stdin.resume();process.stdin.on('end',()=>{console.log(JSON.stringify({type:'assistant',message:{content:[{type:'tool_use',name:'StructuredOutput',input:{name:'search_kalshi',arguments_json:'{"query":"KXFED"}'}}]}}));setTimeout(()=>{},5000)});
`);await chmod(flat,0o755);
 assert.deepEqual(await claudeStreamingModelCall({messages:[],tools:[{name:'search_kalshi'}]},{command:flat,onDelta(){},onUsage(){}}),{content:'',tool_calls:[{function:{name:'search_kalshi',arguments:{query:'KXFED'}}}]});
 // Its own calls carry JSON values as strings or wrap the arguments in arguments_json (2026-11-11 routing evals: load_tools
 // loaded nothing from groups:'["perps"]' and get_funding lost its symbol). They are decoded where the schema asks for that type.
 const stringly=join(dir,'stringly');
 await writeFile(stringly,`#!/usr/bin/env node
const input=JSON.parse(process.env.FIXTURE_INPUT);process.stdin.resume();process.stdin.on('end',()=>{console.log(JSON.stringify({type:'assistant',message:{content:[{type:'tool_use',name:process.env.FIXTURE_TOOL,input}]}}));setTimeout(()=>{},5000)});
`);await chmod(stringly,0o755);
 const schema={type:'object',properties:{groups:{type:'array'},days:{type:'number'},symbol:{type:'string'},note:{type:'string'}}};
 const call=async(tool,input)=>{process.env.FIXTURE_TOOL=tool;process.env.FIXTURE_INPUT=JSON.stringify(input);try{return (await claudeStreamingModelCall({messages:[],tools:[{type:'function',function:{name:tool,parameters:schema}}]},{command:stringly,onDelta(){},onUsage(){}})).tool_calls[0].function.arguments}finally{delete process.env.FIXTURE_TOOL;delete process.env.FIXTURE_INPUT}};
 assert.deepEqual(await call('load_tools',{groups:'["perps"]',days:'7',symbol:'7',note:'[x]'}),{groups:['perps'],days:7,symbol:'7',note:'[x]'},'typed values decode; string fields stay strings');
 assert.deepEqual(await call('get_funding',{arguments_json:'{"symbol":"BTC","days":"7"}'}),{symbol:'BTC',days:7},'wrapped arguments unwrap');
 assert.deepEqual(await call('get_funding',{groups:'not json',days:'seven'}),{groups:'not json',days:'seven'},'an undecodable value is left for the tool to reject');
 // A tool that was not offered is not turned into a request.
 await assert.rejects(claudeStreamingModelCall({messages:[],tools:[{name:'other_tool'}]},{command:direct,onDelta(){},onUsage(){}}),/Claude request failed|timed out|invalid/);
 // A second ChatGPT account runs the same Codex with its own login folder.
 const homeBin=join(dir,'home');
 await writeFile(homeBin,`#!/usr/bin/env node
let buf='';process.stdin.on('data',c=>{buf+=c;let i;while((i=buf.indexOf('\\n'))>=0){const m=JSON.parse(buf.slice(0,i));buf=buf.slice(i+1);if(m.id===1)console.log(JSON.stringify({id:1,result:{}}));if(m.id===2)console.log(JSON.stringify({id:2,result:{thread:{id:'thread'}}}));if(m.id===3){console.log(JSON.stringify({method:'item/agentMessage/delta',params:{delta:JSON.stringify({content:String(process.env.CODEX_HOME),tool_calls:[]})}}));console.log(JSON.stringify({method:'turn/completed',params:{turn:{status:'completed'}}}));}}});
`);await chmod(homeBin,0o755);
 assert.equal((await codexStreamingModelCall({messages:[],tools:[]},{command:homeBin,codexHome:'/tmp/second-codex',onDelta(){},onUsage(){}})).content,'/tmp/second-codex');
 // Per-call records need the model and the cache split from the provider itself (latency plan item 4, 2026-11-09).
 // Without cache counts (the first provider above) the totals keep their meaning and no split is invented.
 const cached=join(dir,'cached');
 await writeFile(cached,`#!/usr/bin/env node
const result={content:'hello',tool_calls:[]};
if(process.argv.includes('app-server')){
 let buf='';process.stdin.on('data',c=>{buf+=c;let i;while((i=buf.indexOf('\\n'))>=0){const m=JSON.parse(buf.slice(0,i));buf=buf.slice(i+1);if(m.id===1)console.log(JSON.stringify({id:1,result:{}}));if(m.id===2)console.log(JSON.stringify({id:2,result:{thread:{id:'thread'},model:'fixture-codex-model'}}));if(m.id===3){console.log(JSON.stringify({method:'thread/tokenUsage/updated',params:{tokenUsage:{last:{inputTokens:120,cachedInputTokens:90,outputTokens:5},modelContextWindow:1000}}}));console.log(JSON.stringify({method:'item/agentMessage/delta',params:{delta:JSON.stringify(result)}}));console.log(JSON.stringify({method:'turn/completed',params:{turn:{status:'completed'}}}));}}});
}else{process.stdin.resume();process.stdin.on('end',()=>{console.log(JSON.stringify({type:'system',subtype:'init',model:'fixture-claude-model'}));console.log(JSON.stringify({type:'result',structured_output:result,duration_api_ms:1234,usage:{input_tokens:8,cache_read_input_tokens:70,cache_creation_input_tokens:10,output_tokens:4}}));});}
`);await chmod(cached,0o755);
 const split={};for(const [name,call] of [['codex',codexStreamingModelCall],['claude',claudeStreamingModelCall]]){const usage=[];await call({messages:[],tools:[]},{command:cached,onDelta(){},onUsage:x=>usage.push(x)});split[name]=usage[0]}
 assert.equal(split.codex.model,'fixture-codex-model','Codex names the model that answered');
 assert.equal(split.codex.input_tokens,120);assert.equal(split.codex.cached_input_tokens,90,'Codex reports how much input came from cache');
 assert.equal(split.codex.scope,'last provider call');
 assert.equal(split.claude.model,'fixture-claude-model','Claude names the model that answered');
 assert.equal(split.claude.input_tokens,88,'Claude input stays the whole request: new, cache read and cache write');
 assert.equal(split.claude.cached_input_tokens,70);assert.equal(split.claude.cache_write_input_tokens,10);assert.equal(split.claude.api_ms,1234);
 assert.equal(split.claude.scope,'cumulative request input, including cached tokens');
 const plain=[];await claudeStreamingModelCall({messages:[],tools:[]},{command:bin,onDelta(){},onUsage:x=>plain.push(x)});
 assert.equal(plain[0].input_tokens,88);assert.equal(plain[0].scope,'provider-reported input; cache counts unavailable');assert.ok(!Number.isFinite(plain[0].cached_input_tokens),'no cache count is made up');
 // Claude Code asks for 1-hour cache writes (2x input) on a subscription by default; the desk asks for 5-minute ones
 // (1.25x), since a turn's calls come seconds apart. An owner's own FORCE_PROMPT_CACHING_5M value is left alone.
 const ttl=join(dir,'ttl');
 await writeFile(ttl,`#!/usr/bin/env node
process.stdin.resume();process.stdin.on('end',()=>console.log(JSON.stringify({type:'result',structured_output:{content:String(process.env.FORCE_PROMPT_CACHING_5M),tool_calls:[]},usage:{input_tokens:1,output_tokens:1}})));
`);await chmod(ttl,0o755);
 const asks=async()=>(await claudeStreamingModelCall({messages:[],tools:[]},{command:ttl,onDelta(){},onUsage(){}})).content;
 assert.equal(await asks(),'1','the Claude app is started with 5-minute cache writes');
 process.env.FORCE_PROMPT_CACHING_5M='0';try{assert.equal(await asks(),'0','an owner setting wins')}finally{delete process.env.FORCE_PROMPT_CACHING_5M}
 console.log('Codex and Claude streaming: incremental events and final schema passed');
} finally {await rm(dir,{recursive:true,force:true})}
});
