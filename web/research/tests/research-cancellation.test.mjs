import {test} from 'node:test';
import assert from 'node:assert/strict';
import {runAgentTurn} from '../core/local-research-agent.mjs';
import {codexStreamingModelCall,claudeStreamingModelCall} from '../models/streaming-models.mjs';
import {mkdtempSync,writeFileSync,chmodSync,rmSync} from 'node:fs';
import {join} from 'node:path';
import {tmpdir} from 'node:os';

test('cancelling while a tool is running discards its late result and schedules no further tool',async()=>{
 const controller=new AbortController(),events=[],journal=[];let release,started;
 const ready=new Promise(resolve=>{started=resolve}),gate=new Promise(resolve=>{release=resolve});let calls=0;
 const tool={name:'get_backpack_depth',description:'Fixture',inputSchema:{type:'object',properties:{}},handler:async()=>{started();await gate;return {kind:'backpack_book',symbol:'BTC_USDC'}}};
 const run=runAgentTurn({question:'Inspect the book',tools:[tool],signal:controller.signal,emit:e=>events.push(e),onTool:(...args)=>journal.push(args),modelCall:async()=>{calls++;return {tool_calls:[{function:{name:'get_backpack_depth',arguments:{}}}]}}});
 await ready;controller.abort();release();await assert.rejects(run,/abort/i);
 assert.equal(calls,1);assert.equal(journal.length,0);assert.ok(!events.some(e=>e.type==='book'||e.type==='answer'));
});

test('both provider adapters terminate an aborted request',async()=>{
 const dir=mkdtempSync(join(tmpdir(),'cancel-provider-')),bin=join(dir,'provider');
 try{writeFileSync(bin,'#!/usr/bin/env node\nprocess.stdin.resume();setInterval(()=>{},1000);\n');chmodSync(bin,0o700);
  for(const call of [codexStreamingModelCall,claudeStreamingModelCall]){const controller=new AbortController(),request=call({messages:[],tools:[]},{command:bin,signal:controller.signal});controller.abort();await assert.rejects(request,/abort/i)}
 }finally{rmSync(dir,{recursive:true,force:true})}
});

test('a claim repair call carries an abort signal that is cancelled when the check ends',async()=>{
 const depth={name:'get_backpack_depth',description:'Backpack depth',inputSchema:{type:'object',properties:{}},handler:async()=>({kind:'backpack_book',symbol:'BTC_USDC_PERP',best_bid:75698.6,best_ask:75699.2,spread_bps:0.0792})};
 const replies=[{tool_calls:[{id:'c1',function:{name:'get_backpack_depth',arguments:{}}}]},{content:'The best bid is 75698.6 and the book is deep. The spread is about 3 bps.',tool_calls:[]},{content:'The spread is tight.',tool_calls:[]}];
 let calls=0,repairSignal,liveAtCall;
 const answer=await runAgentTurn({question:'How wide is the Backpack BTC book?',tools:[depth],emit:()=>{},modelCall:async(input,options)=>{calls++;if(calls===3){assert.match(input.messages[0].content,/Sentence:\nThe spread is about 3 bps\./,'fixture: the third call is the repair');repairSignal=options?.signal;liveAtCall=repairSignal?.aborted===false}return replies[Math.min(calls-1,2)]}});
 assert.match(answer,/The spread is tight\.$/,'fixture: the repair was used');
 assert.ok(liveAtCall,'the repair call starts with a live abort signal');
 assert.ok(repairSignal.aborted,'and the signal is aborted once the claim check is over');
});
