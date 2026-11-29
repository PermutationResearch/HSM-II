import {test} from 'node:test';
import assert from 'node:assert/strict';
import { runAgentTurn as runWithOptions } from '../core/local-research-agent.mjs';
import { withEvidence } from './evidence-fixture.mjs';
const runAgentTurn = withEvidence(runWithOptions);
import {codexStreamingModelCall,claudeStreamingModelCall} from '../core/streaming-models.mjs';
import {mkdtempSync,writeFileSync,chmodSync,rmSync} from 'node:fs';
import {join} from 'node:path';
import {tmpdir} from 'node:os';

test('independent reads overlap, each card shows as it lands, and exclusive calls wait',async()=>{
 const started=[],finished=[],events=[];let release;
 const gate=new Promise(resolve=>{release=resolve});
 const read=name=>({name,description:'Fixture',inputSchema:{type:'object',properties:{},additionalProperties:false},handler:async()=>{started.push(name);if(started.length===2)release();await Promise.race([gate,new Promise((_,reject)=>setTimeout(()=>reject(Error('reads did not overlap')),500))]);if(name==='search_polymarket')await new Promise(resolve=>setTimeout(resolve,10));finished.push(name);return name==='search_polymarket'?{kind:'polymarket',events:[],source:name}:{source:name}}});
 const exclusive={name:'research_tool_latency',description:'Fixture',inputSchema:{type:'object',properties:{}},handler:()=>{assert.equal(finished.length,2,'exclusive call waits for both reads');started.push('exclusive');return {kind:'tool_latency'}}};
 let turn=0;await runAgentTurn({question:'Inspect markets',tools:[read('search_polymarket'),read('get_macro_board'),exclusive],emit:e=>events.push(e),modelCall:async()=>turn++?{content:'Here is the evidence.'}:{tool_calls:['search_polymarket','get_macro_board','research_tool_latency'].map(name=>({function:{name,arguments:{}}}))}});
 assert.deepEqual(started,['search_polymarket','get_macro_board','exclusive']);
 assert.deepEqual(finished,['get_macro_board','search_polymarket'],'second request finishes first');
 // Brief §14 (2026-11-08) reversed the old call-order rule: a card shows when its data lands, so the faster read
 // shows first. The model still reads results in call order (tests/agent-latency.test.mjs).
 assert.deepEqual(events.filter(e=>['market','macro','latency'].includes(e.type)).map(e=>e.type),['macro','market','latency']);
});

test('unclassified or duplicate tools remain sequential',async()=>{
 let inFlight=0,peak=0,turn=0;
 const tool=name=>({name,description:'Fixture',inputSchema:{type:'object',properties:{}},handler:async()=>{inFlight++;peak=Math.max(peak,inFlight);await new Promise(resolve=>setTimeout(resolve,5));inFlight--;return {source:name}}});
 await runAgentTurn({question:'Inspect',tools:[tool('get_backpack_depth'),tool('research_tool_latency')],emit:()=>{},modelCall:async()=>turn++?{content:'Done.'}:{tool_calls:['get_backpack_depth','get_backpack_depth','research_tool_latency'].map(name=>({function:{name,arguments:{}}}))}});
 assert.equal(peak,1);
});

test('extra tool calls are deferred explicitly and can be retried in the next step',async()=>{
 const executed=[],events=[];let turn=0;
 const tool={name:'get_backpack_depth',description:'Fixture',inputSchema:{type:'object',properties:{index:{type:'integer'}},required:['index']},handler:({index})=>{executed.push(index);return {source:'fixture'}}};
 const call=index=>({function:{name:'get_backpack_depth',arguments:{index}}});
 await runAgentTurn({question:'Inspect the books',tools:[tool],emit:e=>events.push(e),modelCall:async({messages})=>{
  if(turn++===0)return {tool_calls:[0,1,2,3,4].map(call)};
  if(turn===2){assert.deepEqual(executed,[0,1,2,3]);assert.match(JSON.stringify(messages),/deferred/i);return {tool_calls:[call(4)]};}
  return {content:'Here is the evidence.'};
 }});
 assert.deepEqual(executed,[0,1,2,3,4]);assert.ok(events.some(e=>e.type==='answer'));
});

test('both streaming adapters accept a provider response with five calls',async()=>{
 const dir=mkdtempSync(join(tmpdir(),'research-multi-call-')),bin=join(dir,'provider');
 try{
  writeFileSync(bin,`#!/usr/bin/env node
const output={content:'',tool_calls:Array.from({length:5},(_,i)=>({name:'get_backpack_depth',arguments_json:JSON.stringify({index:i})}))};
if(process.argv.includes('app-server')){let buffer='';process.stdin.on('data',chunk=>{buffer+=chunk;let n;while((n=buffer.indexOf('\\n'))>=0){const line=buffer.slice(0,n);buffer=buffer.slice(n+1);const m=JSON.parse(line);if(m.id===1)console.log(JSON.stringify({id:1,result:{}}));if(m.id===2)console.log(JSON.stringify({id:2,result:{thread:{id:'test'}}}));if(m.id===3){console.log(JSON.stringify({method:'item/agentMessage/delta',params:{delta:JSON.stringify(output)}}));console.log(JSON.stringify({method:'turn/completed',params:{turn:{status:'completed'}}}));}}});}else{process.stdin.resume();process.stdin.on('end',()=>console.log(JSON.stringify({type:'result',structured_output:output})));}
`);chmodSync(bin,0o700);
  for(const adapter of [codexStreamingModelCall,claudeStreamingModelCall])assert.equal((await adapter({messages:[],tools:[]},{command:bin})).tool_calls.length,5);
 }finally{rmSync(dir,{recursive:true,force:true})}
});
