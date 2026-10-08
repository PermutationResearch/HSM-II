import assert from 'node:assert/strict';
import { test } from 'node:test';
import { BACKGROUND_CONTEXT, withCancel } from '@earendil-works/chord/context';
import { runWorkflowScript } from './workflow-script.mjs';

function fixture() {
  const children = new Map(), memos = new Map(), prompts = [];
  let active = 0, peak = 0;
  const subagents = {
    async spawn(_parent, spec) {prompts.push(spec.prompt); active++;peak=Math.max(active,peak);
      children.set(spec.requestId,spec);return {id:spec.requestId};},
    async result(_parent,id) {const spec=children.get(id);await new Promise(resolve=>setTimeout(resolve,spec.prompt==='slow'?50:2));active--;
      return {status:'completed',text:spec.prompt};},
  };
  const api={taskId:7,conversationId:1,async memo(key,value,ctx) {if(ctx!==undefined)memos.set(key,value);return memos.get(key);}};
  return {subagents,api,ctx:BACKGROUND_CONTEXT,timeoutMs:3000,prompts,peak:()=>peak};
}

test('scripts stream pipeline chains, bound workers and replay existing children',async()=>{
  const f=fixture();
  const script=`export const meta={name:'stream',description:'stream'};
    phase('scan'); log(args.note);
    return await pipeline(['fast','slow'], item=>agent(item), (value,item)=>agent('next:'+item));`;
  const first=await runWorkflowScript({...f,script,args:{note:'start'},maxWorkers:2});
  assert.deepEqual(first.result,['next:fast','next:slow']);assert.equal(f.peak(),2);
  assert.ok(f.prompts.indexOf('next:fast')<f.prompts.indexOf('next:slow'));
  assert.equal(first.events[0].type,'phase');
  assert.deepEqual((await runWorkflowScript({...f,script,args:{note:'start'},maxWorkers:2})).result,first.result);
  assert.equal(f.prompts.length,4);
});

test('scripts have no host closures, module access or nondeterministic globals',async()=>{
  for(const script of [
    `return agent.constructor('return process')()`,
    `return args.constructor.constructor('return process')()`,
    `return eval('1')`, `return Math.random()`, `return Date.now()`,
    `return import('node:fs')`, `return process.env`, `return require('node:fs')`,
  ]) await assert.rejects(runWorkflowScript({...fixture(),script}));
});

test('infinite loops and asynchronous infinite loops obey finite deadlines',async()=>{
  for(const script of [`while(true){}`,`while(true){await Promise.resolve()}`])
    await assert.rejects(runWorkflowScript({...fixture(),script,timeoutMs:100}),/deadline|timed out/);
});

test('un-awaited children are stopped and joined before a failed run returns',async()=>{
  const f=fixture();let stopped=false, joined=false;
  f.subagents.stop=async()=>{stopped=true;};
  f.subagents.result=async()=>{await new Promise(resolve=>setTimeout(resolve,30));joined=true;return {status:'completed',text:'ok'};};
  await assert.rejects(runWorkflowScript({...f,script:`agent('forgot'); return 'early';`}),/Un-awaited/);
  assert.equal(stopped,true);assert.equal(joined,true);
});

test('script results reject cycles, exotic objects and nonfinite JSON values',async()=>{
  for (const script of [`return Infinity`, `return ()=>1`, `return new Map()`,
    `const a={}; a.self=a; return a`, `return [,1]`, `return {[Symbol('key')]:1}`])
    await assert.rejects(runWorkflowScript({...fixture(),script}),/JSON|symbol|sparse/);
});

test('pipeline advances a completed item while a sibling remains in its first stage',async()=>{
  const f=fixture();
  let releaseSlow;
  const slowGate=new Promise(resolve=>{releaseSlow=resolve;});
  f.subagents.result=async(_parent,id)=>{
    const prompt=id.endsWith(':0')?'fast':id.endsWith(':1')?'slow':'next';
    if(prompt==='slow') await slowGate;
    if(prompt==='next') releaseSlow();
    return {status:'completed',text:prompt};
  };
  const details=await runWorkflowScript({...f,timeoutMs:1000,maxWorkers:2,
    script:`return await pipeline(['fast','slow'], item=>agent(item), (value,item)=>agent('next:'+item));`});
  assert.equal(details.status,'completed');assert.equal(details.result.length,2);
});

test('parent cancellation terminates the worker and stops and joins owned children with an uncancelled context', async () => {
  const f=fixture();
  const {context,cancel}=withCancel(BACKGROUND_CONTEXT);
  let entered;
  const admitted=new Promise(resolve=>{entered=resolve;});
  let finishChild, stopped=false, joined=false;
  const completion=new Promise(resolve=>{finishChild=resolve;});
  f.subagents.result=async (_parent,_id,ctx)=>{
    if (ctx.abortSignal) {entered(); await completion; throw new Error('parent wait aborted');}
    assert.equal(ctx.abortSignal,undefined); await completion; joined=true;
    return {status:'aborted'};
  };
  f.subagents.stop=async (_parent,_id,ctx)=>{
    assert.equal(ctx.abortSignal,undefined); stopped=true;finishChild();
  };
  const run=runWorkflowScript({...f,ctx:context,timeoutMs:10000,script:`await agent('waiting'); while(true) {await Promise.resolve()}`});
  const rejection=assert.rejects(run,/Workflow aborted/);
  await admitted;cancel();await rejection;
  assert.equal(stopped,true);assert.equal(joined,true);
});

test('pre-aborted workflows never admit children',async()=>{
  const f=fixture(); const {context,cancel}=withCancel(BACKGROUND_CONTEXT);cancel();
  await assert.rejects(runWorkflowScript({...f,ctx:context,script:`return await agent('must not start')`}),/Workflow aborted/);
  assert.equal(f.prompts.length,0);
});

test('cancellation joins a child whose admission finishes after the parent abort',async()=>{
  const f=fixture(); const {context,cancel}=withCancel(BACKGROUND_CONTEXT);
  let entered,release;
  const admitting=new Promise(resolve=>{entered=resolve;});
  const admission=new Promise(resolve=>{release=resolve;});
  f.subagents.spawn=async()=>{entered();await admission;return {id:'late-child'};};
  let stopped=false,joined=false;
  f.subagents.stop=async (_parent,id,ctx)=>{assert.equal(id,'late-child');assert.equal(ctx.abortSignal,undefined);stopped=true;};
  f.subagents.result=async (_parent,id,ctx)=>{assert.equal(ctx.abortSignal,undefined);assert.equal(stopped,true);joined=true;return {status:'aborted'};};
  const rejection=assert.rejects(runWorkflowScript({...f,ctx:context,script:`return await agent('late')`}),/Workflow aborted/);
  await admitting;cancel();release();await rejection;assert.equal(joined,true);
});
