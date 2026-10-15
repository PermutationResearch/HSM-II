import test from 'node:test';
import assert from 'node:assert/strict';
import { handleOpenUI, OpenUIRequestError } from '../app/lib/openui-server.ts';
import { encodeOpenUISurface } from '../app/lib/openui-surface-storage.ts';
const companyId='11111111-1111-4111-8111-111111111111';
const surfaceId='22222222-2222-4222-8222-222222222222';
const runId='33333333-3333-4333-8333-333333333333';
const threadId='44444444-4444-4444-8444-444444444444';
const source='root = Stack([Form("plan", "Team plan", [{name:"owner",label:"Owner",type:"text",required:true},{name:"seats",label:"Seats",type:"number",min:1,max:100,initialValue:8}], "Send plan")])';
function fixture() {
  const calls=[];
  const surface={id:surfaceId,companyId,owner:'agent:test',revision:1,lifecycle:'active',provenance:{kind:'agent',sourceId:'test'},createdAt:'now',updatedAt:'now',content:encodeOpenUISurface({schema:'company-os-openui.snapshot.v1',source,state:{}},{title:'Team plan',runId,formIds:['plan']})};
  const state={}; const replays=new Map();
  const backend=async(method,path,body)=>{
    calls.push({method,path,body});
    if(path.at(-1)==='input-state') return {revision:surface.revision,state};
    if(path.at(-1)===surfaceId) return structuredClone(surface);
    if(path.at(-1)==='events') {
      if(replays.has(body.idempotencyKey)) {
        const prior=replays.get(body.idempotencyKey);
        if (JSON.stringify(body) !== JSON.stringify(prior.body)) throw new OpenUIRequestError('Idempotency key was already used with a different request', 409);
        return {...prior.result,replayed:true};
      }
      if (body.expectedRevision !== surface.revision) throw new OpenUIRequestError('Surface revision conflict', 409);
      state[body.nodeKey]=body.input;
      const result={revision:++surface.revision};
      if(body.eventType==='surface.submit') result.threadId=threadId;
      replays.set(body.idempotencyKey,{body,result}); return result;
    }
    if(path.at(-1)==='agent-chat') return {};
    if(path.at(-1)==='surfaces') return [];
    throw new Error('unexpected backend call');
  };
  return {calls,surface,state,backend};
}
test('server compiles inert data and refuses execution and unscoped bindings',async()=>{
  const f=fixture();
  const {document}=await handleOpenUI({operation:'compile',source},f.backend);
  assert.equal(document.root.props.children[0].typeName,'Form');
  assert.equal(f.calls.length,0);
  await assert.rejects(handleOpenUI({operation:'compile',source:'root = Stack([GroundedRecord("task:'+runId+'")])'},f.backend),/company session/);
  await assert.rejects(handleOpenUI({operation:'compile',source:'q = Mutation("approve", {})\n'+source},f.backend));
});
test('company compile does not read unrelated Surface documents',async()=>{
  const f=fixture();
  await handleOpenUI({operation:'compile',companyId,source},f.backend);
  assert.deepEqual(f.calls,[]);
});
test('grounded fields use scoped server readback and exclude metadata',async()=>{
  const calls=[];
  const {document}=await handleOpenUI({operation:'compile',companyId,source:'root = Stack([GroundedRecord("task:'+runId+'")])'},async(method,path)=>{
    calls.push(path); return {title:'Saved task',state:'in_progress',priority:2,secret:'never emit',metadata:{command:'never execute'}};
  });
  assert.deepEqual(calls,[['companies',companyId,'tasks',runId]]);
  assert.equal(document.bindings['task:'+runId].title,'Saved task');
  assert.doesNotMatch(JSON.stringify(document),/secret|metadata|never emit|never execute/);
});
test('publish aligns title admission with the 160-byte Surface contract',async()=>{
  for (const title of ['x'.repeat(160), 'é'.repeat(80)]) {
    const f=fixture();
    await handleOpenUI({operation:'publish',companyId,source,state:{},title,runId,idempotencyKey:'title-ok'},f.backend);
    assert.equal(f.calls.at(-1).body.content.title,title);
  }
  for (const title of ['x'.repeat(161), 'é'.repeat(81)]) {
    const f=fixture();
    await assert.rejects(handleOpenUI({operation:'publish',companyId,source,state:{},title,runId,idempotencyKey:'title-bad'},f.backend),/oversized|Invalid interactive UI Surface metadata/);
    assert.equal(f.calls.some(call=>call.method==='POST'),false);
  }
});
test('draft save and fresh read restore validated persisted values',async()=>{
  const f=fixture();
  await handleOpenUI({operation:'save',companyId,surfaceId,formId:'plan',values:{owner:'Ada',seats:12},expectedRevision:1,idempotencyKey:'save'},f.backend);
  const read=await handleOpenUI({operation:'read',companyId,surfaceId},f.backend);
  assert.deepEqual(read.state.plan,{owner:'Ada',seats:12});
  assert.equal(read.surface.revision,2);
});
test('submission queues governed events, resumes existing chat and replays',async()=>{
  const f=fixture();
  const input={operation:'submit',companyId,surfaceId,formId:'plan',values:{owner:'Ada',seats:12},expectedRevision:1,idempotencyKey:'once'};
  await handleOpenUI(input,f.backend); await handleOpenUI(input,f.backend);
  assert.equal(f.surface.revision,2);
  assert.equal(f.calls.filter(c=>c.path.at(-1)==='events')[0].body.eventType,'surface.submit');
  assert.deepEqual(f.calls.filter(c=>c.path.at(-1)==='agent-chat')[0].body,{operation:'obtain',thread_id:threadId,message:''});
});
test('host refuses invalid fields, impersonated declarations and tenants before mutation',async()=>{
  for(const values of [{owner:'Ada',seats:101},{owner:'Ada',seats:8,approve:true},{owner:'Ada',seats:'8'}]) {
    const f=fixture();
    await assert.rejects(handleOpenUI({operation:'submit',companyId,surfaceId,formId:'plan',values,expectedRevision:1,idempotencyKey:'bad'},f.backend));
    assert.equal(f.calls.some(c=>c.method==='POST'),false);
  }
  const f=fixture(); f.surface.companyId=runId;
  await assert.rejects(handleOpenUI({operation:'read',companyId,surfaceId},f.backend),/company Surface/);
  const g=fixture();g.surface.content.tree.children.at(-1).maxLength=100;
  await assert.rejects(handleOpenUI({operation:'submit',companyId,surfaceId,formId:'plan',values:{owner:'Ada',seats:8},expectedRevision:1,idempotencyKey:'bad'},g.backend),/snapshot|declarations/);
});
test('memory bindings decode the canonical entry envelope and body',async()=>{
  const {document}=await handleOpenUI({operation:'compile',companyId,source:'root = Stack([GroundedRecord("memory:'+runId+'")])'},async(method,path)=>path.at(-1)==='surfaces'?[]:{entry:{id:runId,company_id:companyId,title:'Saved policy',body:'Use the recorded owner.',scope:'company'},provenance:{secret:'excluded'}});
  const record=document.bindings['memory:'+runId];
  assert.equal(record.title,'Saved policy');
  assert.ok(record.fields.some(field=>field.value==='Use the recorded owner.'));
  assert.doesNotMatch(JSON.stringify(document),/excluded/);
});
test('a chat resume conflict preserves queued input identity for safe retry',async()=>{
  const f=fixture(); let failed=true;
  const backend=async(method,path,body)=>{
    if(path.at(-1)==='agent-chat' && failed) { failed=false; throw new Error('thread is busy'); }
    return f.backend(method,path,body);
  };
  const input={operation:'submit',companyId,surfaceId,formId:'plan',values:{owner:'Ada',seats:8},expectedRevision:1,idempotencyKey:'resume-once'};
  await assert.rejects(handleOpenUI(input,backend),error=>error.status===503 && /Response queued/.test(error.message));
  await handleOpenUI(input,backend);
  assert.equal(f.surface.revision,2,'retry resumes instead of queueing a duplicate');
});
test('accepted submit replays after a later revision removes its form',async()=>{
  const f=fixture();
  const input={operation:'submit',companyId,surfaceId,formId:'plan',values:{owner:'Ada',seats:8},expectedRevision:1,idempotencyKey:'revision-replay'};
  await handleOpenUI(input,f.backend);
  f.surface.revision=2;
  f.surface.content.tree.children=f.surface.content.tree.children.filter(node=>node.key!=='form-plan');
  const replay=await handleOpenUI(input,f.backend);
  const events=f.calls.filter(call=>call.path.at(-1)==='events');
  assert.equal(events.length,2,'retry reaches the backend replay seam');
  assert.deepEqual(events[1].body,events[0].body);
  assert.equal(replay.replayed,true);
  assert.equal(f.calls.filter(call=>call.path.at(-1)==='agent-chat').length,2,'replay resumes the existing AgentChat input through the shared completion path');
  await assert.rejects(handleOpenUI({...input,values:{owner:'Ada',seats:9}},f.backend), error => error.status === 409);
  assert.equal(f.calls.filter(call=>call.path.at(-1)==='events').length,3,'changed body is checked by backend idempotency');
});
test('replay preserves the original request body when optional values are omitted or reordered',async()=>{
  for (const values of [{seats:8,owner:'Ada'},{owner:'Ada'}]) {
    const f=fixture();
    const input={operation:'submit',companyId,surfaceId,formId:'plan',values,expectedRevision:1,idempotencyKey:`body-${JSON.stringify(values)}`};
    await handleOpenUI(input,f.backend);
    f.surface.revision=2;
    f.surface.content.tree.children=f.surface.content.tree.children.filter(node=>node.key!=='form-plan');
    const replay=await handleOpenUI(input,f.backend);
    assert.equal(replay.replayed,true);
    const events=f.calls.filter(call=>call.path.at(-1)==='events');
    assert.equal(events[0].body.input,JSON.stringify(values));
    assert.deepEqual(events[1].body,events[0].body);
  }
});
