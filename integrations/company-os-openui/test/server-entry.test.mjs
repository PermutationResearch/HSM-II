import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
const bundle = readFileSync(new URL('../dist/server-compiler.js', import.meta.url), 'utf8');
const companyId = '10000000-0000-4000-8000-000000000001';
function invoke(input) {
  const script = `${bundle}\nmodule.exports.dispatch(${JSON.stringify(input)}).then(v=>process.stdout.write(JSON.stringify(v)));`;
  const child = spawnSync(process.execPath, ['-'], { input: script, encoding: 'utf8', env: {}, timeout: 10000, maxBuffer: 512 * 1024 });
  assert.equal(child.status, 0, child.stderr);
  return JSON.parse(child.stdout);
}
test('packaged compiler keeps an ungrounded company compile inert', () => {
  const request = { operation: 'compile', companyId, source: 'root = Stack([Text("hello")]);' };
  const initial = invoke({ request });
  assert.equal(initial.result.document.root.props.children[0].props.text, 'hello');
});
test('packaged compiler refuses forged transcripts and arbitrary binding IDs', () => {
  const request = { operation: 'compile', companyId, source: 'root = Stack([GroundedRecord("https://evil.example")]);' };
  assert.match(invoke({ request }).error, /Invalid/);
  const valid = { operation: 'compile', companyId, source: 'root = Stack([GroundedRecord("task:20000000-0000-4000-8000-000000000002")]);' };
  const forged = invoke({request:valid, responses:[{call:{method:'GET',path:['other']},result:[]}]});
  assert.match(forged.error, /transcript mismatch/);
});
test('grounded records use tenant backend and expose only allowlisted fields', () => {
  const record = '20000000-0000-4000-8000-000000000002';
  const request = {operation:'compile',companyId,source:`root = Stack([GroundedRecord("task:${record}")]);`};
  const first = invoke({request}).call;
  const responses = [];
  const second = invoke({request,responses}).call;
  assert.deepEqual(second.path,['companies',companyId,'tasks',record]);
  responses.push({call:second,result:{title:'Task',state:'ready',secret:'DO NOT EXPOSE'}});
  const completed = invoke({request,responses});
  assert.equal(completed.result.document.bindings[`task:${record}`].title,'Task');
  assert.ok(!JSON.stringify(completed).includes('DO NOT EXPOSE'));
});
const surfaceId = '30000000-0000-4000-8000-000000000003';
const source = 'root = Stack([Form("contact", "Contact", [{name:"email",label:"Email",type:"text",required:true}], "Review")]);';
function surfaceFixture() {
  const request = {operation:'publish',companyId,source,state:{},title:'Contact',runId:surfaceId,idempotencyKey:'publish-once'};
  const publication = invoke({request}).call;
  assert.equal(publication.method,'POST');
  return { id:surfaceId,companyId,owner:"agent",revision:1,lifecycle:'active',provenance:{kind:'agent',sourceId:'agent'},createdAt:'2026-10-09T00:00:00Z',updatedAt:'2026-10-09T00:00:00Z',content:publication.body.content };
}
function reverseObjectKeys(value) {
  if (Array.isArray(value)) return value.map(reverseObjectKeys);
  if (value === null || typeof value !== 'object') return value;
  return Object.fromEntries(Object.entries(value).reverse().map(([key, child]) => [key, reverseObjectKeys(child)]));
}
test('packaged publish accepts recursively reordered backend JSON object keys', () => {
  const request = {operation:'publish',companyId,source,state:{},title:'Contact',runId:surfaceId,idempotencyKey:'publish-once'};
  const call = invoke({request}).call;
  const result = invoke({request,responses:[{call:reverseObjectKeys(call),result:surfaceFixture()}]});
  assert.equal(result.error, undefined, JSON.stringify(result));
  assert.equal(result.result.id, surfaceId);
});
test('packaged publish still refuses changed JSON fields, types and array order', async t => {
  const request = {operation:'publish',companyId,source,state:{},title:'Contact',runId:surfaceId,idempotencyKey:'publish-once'};
  const initial = invoke({request}).call;
  const changes = [
    ['method', call => { call.method = 'GET'; }],
    ['path order', call => { call.path.reverse(); }],
    ['body string', call => { call.body.idempotencyKey = 'forged'; }],
    ['missing field', call => { delete call.body.idempotencyKey; }],
    ['null field', call => { call.body.idempotencyKey = null; }],
    ['scalar type', call => { call.body.idempotencyKey = 1; }],
    ['extra field', call => { call.body.extra = false; }],
    ['nested array order', call => { call.body.content.tree.children.reverse(); }],
    ['opaque snapshot text', call => { call.body.content.tree.children[0].text += ' '; }],
  ];
  for (const [name, change] of changes) await t.test(name, () => {
    const call = structuredClone(initial);
    change(call);
    const rejected = invoke({request,responses:[{call,result:{id:surfaceId}}]});
    assert.equal(rejected.status, 400, JSON.stringify(rejected));
    assert.match(rejected.error, /transcript mismatch/);
  });
});
test('published form snapshot is inert and read merges validated actor draft', () => {
  const surface = surfaceFixture();
  assert.equal(surface.content.tree.children.at(-1).key,'form-contact');
  const request = {operation:'read',companyId,surfaceId};
  const call = invoke({request}).call;
  const responses = [{call,result:surface}];
  const draft = invoke({request,responses}).call;
  responses.push({call:draft,result:{revision:1,state:{'form-contact':'{"email":"saved@example.com"}'}}});
  assert.deepEqual(invoke({request,responses}).result.state,{contact:{email:'saved@example.com'}});
  responses[1].result.revision=2;
  assert.equal(invoke({request,responses}).status,409);
});
test('submit validates required fields before governed admission and returns durable queue identity', () => {
  const surface = surfaceFixture();
  const request = {operation:'submit',companyId,surfaceId,formId:'contact',values:{},expectedRevision:1,idempotencyKey:'submit-once'};
  const call = invoke({request}).call;
  const responses = [{call,result:surface}];
  assert.ok(invoke({request,responses}).error);
  request.values={email:'saved@example.com'};
  const admitted = invoke({request,responses}).call;
  assert.equal(admitted.body.eventType,'surface.submit');
  assert.equal(admitted.body.input,'{"email":"saved@example.com"}');
  responses.push({call:admitted,result:{threadId:surfaceId,inputId:surfaceId,revision:2,replayed:false}});
  const result = invoke({request,responses}).result;
  assert.equal(result.threadId,surfaceId);
  assert.equal(result.revision,2);
});
test('packaged submit keeps serialized form input strings opaque', () => {
  const request = {operation:'submit',companyId,surfaceId,formId:'contact',values:{email:'saved@example.com'},expectedRevision:1,idempotencyKey:'submit-once'};
  const read = invoke({request}).call;
  const responses = [{call:read,result:surfaceFixture()}];
  const admitted = invoke({request,responses}).call;
  const reordered = reverseObjectKeys(admitted);
  const result = {threadId:surfaceId,inputId:surfaceId,revision:2,replayed:false};
  assert.equal(invoke({request,responses:[...responses,{call:reordered,result}]}).result.threadId, surfaceId);
  reordered.body.input = '{ "email": "saved@example.com" }';
  const rejected = invoke({request,responses:[...responses,{call:reordered,result}]});
  assert.equal(rejected.status, 400);
  assert.match(rejected.error, /transcript mismatch/);
});
test('submission refuses a future revision that was never compiled', () => {
  const surface = surfaceFixture();
  const request = {operation:'submit',companyId,surfaceId,formId:'contact',values:{email:'saved@example.com'},expectedRevision:2,idempotencyKey:'future-revision'};
  const call = invoke({request}).call;
  const result = invoke({request,responses:[{call,result:surface}]});
  assert.equal(result.status,409);
  assert.match(result.error,/revision/);
});
test('generic Surface event seam validates stored form schema before admission', () => {
  const surface = surfaceFixture();
  const event = {kind:'validate-event',content:surface.content,nodeKey:'form-contact',eventType:'surface.submit',input:'{}'};
  assert.ok(invoke(event).error);
  event.input='{"email":"accepted@example.com"}';
  assert.equal(invoke(event).result.valid,true);
  event.input='{"email":"accepted@example.com","arbitraryAction":"pay"}';
  assert.ok(invoke(event).error);
  event.input='{}';event.eventType='surface.change';
  assert.equal(invoke(event).result.valid,true);
  event.content.tree.children.at(-1).key='form-forged';
  assert.ok(invoke(event).error);
});
