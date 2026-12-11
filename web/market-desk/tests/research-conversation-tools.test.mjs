import test from 'node:test';
import assert from 'node:assert/strict';
import {createConversationTools} from '../research/research-conversation-tools.mjs';

const forbidden=()=>assert.fail('Metadata construction must not read conversation or monitor data');

test('metadata-only construction exposes every conversation tool without accessing missing memory',()=>{
 const tools=createConversationTools({memory:null,chatMemory:{list:forbidden,recover:forbidden,readMessage:forbidden},threadId:null,activeChats:new Set(),recallJudge:forbidden,jobs:{monitorStatus:forbidden}});
 assert.deepEqual(Object.values(tools).map(tool=>tool.name),['research_memory_zoom','research_memory_recover','research_memory_read_message','research_memory_threads','research_context_files']);
 for(const tool of Object.values(tools)){
  assert.equal(tool.annotations,undefined,`${tool.name} must not gain an automatic preview annotation`);
  assert.equal(typeof tool.handler,'function');assert.equal(tool.inputSchema.type,'object');assert.equal(tool.inputSchema.additionalProperties,false);
 }
 assert.deepEqual(tools.zoomTool.inputSchema.required,['id','n']);
 assert.deepEqual(tools.contextFilesTool.inputSchema.required,['action','path']);
});

test('zoom, recovery and message reads retain the existing public memory arguments',()=>{
 const tools=createConversationTools({
  memory:{zoom:(id,n,depth)=>{assert.deepEqual([id,n,depth],[4,2,1]);return 'Retained current-thread messages';}},
  chatMemory:{
   recover:(id,options)=>{assert.equal(id,'earlier-thread');assert.deepEqual(options,{start:3,limit:7});return {entries:['saved message']};},
   readMessage:(id,options)=>{assert.equal(id,'earlier-thread');assert.deepEqual(options,{message_id:9,offset:10,limit:200});return {text:'A bounded original message'};},
  },threadId:'current-thread',activeChats:new Set(),recallJudge:null,jobs:null,
 });
 assert.deepEqual(tools.zoomTool.handler({id:4,n:2}),{text:'Retained current-thread messages'});
 assert.deepEqual(tools.recoverTool.handler({conversation_id:'earlier-thread',start:3,limit:7}),{entries:['saved message']});
 assert.deepEqual(tools.readMessageTool.handler({conversation_id:'earlier-thread',message_id:9,offset:10,limit:200}),{text:'A bounded original message'});
});

test('context paths bind lazily to the current conversation and current monitor projection',()=>{
 let memoryReads=0,monitorReads=0;
 const memory={get log(){memoryReads++;return [{i:2,kind:'tool',date:'2026-11-29',text:JSON.stringify({name:'get_series',payload:{private:'not projected'}})}];}};
 const tools=createConversationTools({memory,chatMemory:null,threadId:'current-thread',activeChats:new Set(),recallJudge:null,jobs:{monitorStatus:()=>{monitorReads++;return [{product:'pinechart',checked_at:123,status:'ok',stale:false,report:{private:'not projected'}}];}}});
 assert.equal(memoryReads,0);assert.equal(monitorReads,0);
 assert.deepEqual(tools.contextFilesTool.handler({action:'list',path:'/'}).entries.map(entry=>entry.path),['/logs','/state']);
 assert.equal(monitorReads,0,'listing virtual directories does not read monitoring data');
 const logs=tools.contextFilesTool.handler({action:'read',path:'/logs/current.json'});
 assert.equal(logs.conversation_id,'current-thread');assert.equal(logs.entries[0].tool,'get_series');assert.ok(!JSON.stringify(logs).includes('not projected'));
 const state=tools.contextFilesTool.handler({action:'read',path:'/state/research-monitor.json'});
 assert.deepEqual(state.products,[{product:'pinechart',checked_at:123,status:'ok',stale:false}]);assert.equal(monitorReads,1);assert.ok(memoryReads>0);
});

test('ordinary thread discovery retains the trimmed question, candidate bounds and relevance judge',async()=>{
 const activeChats=new Set(['running-thread']);
 const threads=[{id:'current-thread',title:'Current question'},...Array.from({length:105},(_,index)=>({id:`thread-${index}`,title:`Earlier question ${index}`,private:'must not leave the listing'}))];
 let judged=false;
 const tools=createConversationTools({memory:null,chatMemory:{list:options=>{assert.equal(options.activeIds,activeChats);return {threads,errors:['unreadable']};}},threadId:'current-thread',activeChats,jobs:null,question:'  What did we decide before?  ',recallJudge:async(question,candidates)=>{
  judged=true;assert.equal(question,'What did we decide before?');assert.equal(candidates.length,99,'the original hundred-row cap applies before excluding the current thread');
  assert.deepEqual(candidates[0],{question:'Earlier question 0',tool:'conversation',args:{id:'thread-0'}});
  assert.ok(!JSON.stringify(candidates).includes('must not leave the listing'));
  return {admitted:[candidates[2]],why:'Related to this question'};
 }});
 const result=await tools.threadsTool.handler();
 assert.equal(judged,true);assert.deepEqual(result,{threads:[{id:'thread-2',title:'Earlier question 2'}],unreadable_count:1,gate:{judged:true,candidates:30,admitted:1,why:'Related to this question'}});
});

test('explicit all:true lists metadata without invoking the relevance judge',async()=>{
 const tools=createConversationTools({memory:null,chatMemory:{list:()=>({threads:[{id:'current-thread',title:'Current'},{id:'earlier-thread',title:'Earlier',turns:['private content']}],errors:['bad-a','bad-b']})},threadId:'current-thread',activeChats:new Set(),recallJudge:()=>assert.fail('An explicit all:true request must bypass judging'),jobs:null});
 assert.deepEqual(await tools.threadsTool.handler({all:true}),{threads:[{id:'earlier-thread',title:'Earlier'}],unreadable_count:2,gate:{judged:false,why:'all conversations requested'}});
});

test('a failed recall judge retains the existing newest-ten fallback and explanation',async()=>{
 const threads=Array.from({length:13},(_,index)=>({id:`thread-${index}`,title:`Earlier question ${index}`}));
 const tools=createConversationTools({memory:null,chatMemory:{list:()=>({threads,errors:[]})},threadId:'current-thread',activeChats:new Set(),recallJudge:async()=>{throw Error('offline');},jobs:null,question:'An earlier decision'});
 assert.deepEqual(await tools.threadsTool.handler({all:false}),{threads:threads.slice(0,10),unreadable_count:0,gate:{judged:false,candidates:13,admitted:10,why:'judge failed (offline): newest ten'}});
});
