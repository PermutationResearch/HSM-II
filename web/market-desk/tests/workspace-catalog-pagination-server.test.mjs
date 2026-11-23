import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync,rmSync} from 'node:fs';
import {join} from 'node:path';
import {tmpdir} from 'node:os';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {createResearchJobs} from '../research-jobs.mjs';
import {researchTools} from '../research-mcp.mjs';
import {createChatMemory} from '../research/chat-memory.mjs';

test('catalog pages are journaled and reopen after the workspace restarts',async()=>{
 const home=mkdtempSync(join(tmpdir(),'workspace-catalog-server-')),thread='b1504cdd-152e-4544-90ef-fad4f0fc516a';let child,jobs;
 try{
  jobs=createResearchJobs({dbPath:join(home,'research.sqlite'),storePath:join(home,'unused')});for(let i=0;i<2;i++)jobs.saveWorkspace({product:'thelma',name:`Rule ${i}`,record:{selection:{rule:[{id:'x',op:'>',value:i}]}}});
  const first=researchTools(jobs,{}).find(tool=>tool.name==='list_workspace_signals').handler({product:'thelma',limit:1});await jobs.close();jobs=null;
  const memory=createChatMemory({home,modelCall:async()=>({content:'Fixture'})});memory.open(thread).append([{kind:'user',text:'Catalog'},{kind:'tool',text:JSON.stringify({name:'list_workspace_signals',args:{product:'thelma'},payload:first})},{kind:'talk',text:'Ready.'}]);memory.close();
  async function start(){child=spawn(process.execPath,['research/local-workspace-server.mjs'],{cwd:new URL('..',import.meta.url),env:{...process.env,MARKET_DESK_HOME:home,MARKET_DESK_RESEARCH_STORE:join(home,'unused'),RESEARCH_WORKSPACE_PORT:'0'},stdio:['ignore','pipe','pipe']});return await new Promise((resolve,reject)=>{let out='',err='';const timer=setTimeout(()=>reject(Error(`Server did not start: ${err}`)),15000);child.on('error',reject);child.stderr.on('data',chunk=>{err+=chunk});child.stdout.on('data',chunk=>{out+=chunk;const match=out.match(/Research workspace: (http:\/\/[^\s]+)/);if(match){clearTimeout(timer);resolve(match[1])}});child.on('exit',code=>{clearTimeout(timer);if(code)reject(Error(`Server exited ${code}: ${err}`))})});}
  let url=await start();const post=body=>fetch(new URL('workspace-signal-page',url),{method:'POST',headers:{origin:new URL(url).origin,'content-type':'application/json'},body:JSON.stringify(body)}),args={thread_id:thread,product:'thelma',offset:1,limit:1,expected_source_sha256:first.source_sha256};
  const response=await post(args),page=await response.json();assert.equal(response.status,200,JSON.stringify(page));assert.equal(page.journaled,true);assert.equal(page.offset,1);assert.notEqual(page.signals[0].id,first.signals[0].id);assert.notEqual((await post({...args,expected_source_sha256:'0'.repeat(64)})).status,200);
  child.kill('SIGTERM');await once(child,'exit');url=await start();const restored=await (await fetch(new URL('threads',url))).json(),turns=restored.threads.find(item=>item.id===thread).turns;assert.ok(turns.some(turn=>turn.events.some(event=>event.name==='list_workspace_signals'&&event.data.offset===1&&event.data.signals[0].id===page.signals[0].id)));
 }finally{if(child?.exitCode===null){child.kill('SIGTERM');await once(child,'exit')}await jobs?.close();rmSync(home,{recursive:true,force:true})}
});
