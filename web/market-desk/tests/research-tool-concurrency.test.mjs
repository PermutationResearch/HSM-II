import {test} from 'node:test';
import assert from 'node:assert/strict';
import {runAgentTurn} from '../research/local-research-agent.mjs';

test('independent reads overlap and exclusive calls wait while evidence stays ordered',async()=>{
 const started=[],finished=[],events=[];let release;
 const gate=new Promise(resolve=>{release=resolve});
 const read=name=>({name,description:'Fixture',inputSchema:{type:'object',properties:{},additionalProperties:false},handler:async()=>{started.push(name);if(started.length===2)release();await Promise.race([gate,new Promise((_,reject)=>setTimeout(()=>reject(Error('reads did not overlap')),500))]);if(name==='search_polymarket')await new Promise(resolve=>setTimeout(resolve,10));finished.push(name);return name==='search_polymarket'?{kind:'polymarket',events:[],source:name}:{source:name}}});
 const exclusive={name:'research_tool_latency',description:'Fixture',inputSchema:{type:'object',properties:{}},handler:()=>{assert.equal(finished.length,2,'exclusive call waits for both reads');started.push('exclusive');return {kind:'tool_latency'}}};
 let turn=0;await runAgentTurn({question:'Inspect markets',tools:[read('search_polymarket'),read('get_macro_board'),exclusive],emit:e=>events.push(e),modelCall:async()=>turn++?{content:'Here is the evidence.'}:{tool_calls:['search_polymarket','get_macro_board','research_tool_latency'].map(name=>({function:{name,arguments:{}}}))}});
 assert.deepEqual(started,['search_polymarket','get_macro_board','exclusive']);
 assert.deepEqual(finished,['get_macro_board','search_polymarket'],'second request finishes first');
 assert.deepEqual(events.filter(e=>['market','macro','latency'].includes(e.type)).map(e=>e.type),['market','macro','latency']);
});

test('unclassified or duplicate tools remain sequential',async()=>{
 let inFlight=0,peak=0,turn=0;
 const tool=name=>({name,description:'Fixture',inputSchema:{type:'object',properties:{}},handler:async()=>{inFlight++;peak=Math.max(peak,inFlight);await new Promise(resolve=>setTimeout(resolve,5));inFlight--;return {source:name}}});
 await runAgentTurn({question:'Inspect',tools:[tool('get_backpack_depth'),tool('research_tool_latency')],emit:()=>{},modelCall:async()=>turn++?{content:'Done.'}:{tool_calls:['get_backpack_depth','get_backpack_depth','research_tool_latency'].map(name=>({function:{name,arguments:{}}}))}});
 assert.equal(peak,1);
});
