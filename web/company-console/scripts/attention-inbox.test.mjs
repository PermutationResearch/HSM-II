import test from 'node:test';
import assert from 'node:assert/strict';
import { projectAttentionInbox } from '../app/lib/attention-inbox.ts';
test('inbox keeps owner, evidence and inspect-only next action across attention categories', () => {
  const entries = projectAttentionInbox([
    {kind:'task',id:'approval',title:'Approve',state:'waiting_admin',owner:'human'},
    {kind:'task',id:'blocked',title:'Blocked',state:'blocked'},
    {kind:'failure',id:'run',title:'Failed',state:'needs_triage',evidence:['trace:run']},
    {kind:'task',id:'done',title:'Completed',state:'done'},
  ]);
  assert.deepEqual(new Set(entries.map(x => x.category)),new Set(['approval','blocked','failure','review']));
  assert.ok(entries.every(x => x.permittedAction.id === 'inspect' && x.evidence.length));
  assert.equal(entries.find(x => x.id === 'blocked').owner,'Owner not recorded');
  assert.equal(entries.find(x => x.id === 'approval').owner,'human');
});
test('deduplicates canonical references without treating navigation as approval', () => {
  const entries = projectAttentionInbox([{kind:'task',id:'a/b',title:'A',state:'blocked'},{kind:'task',id:'a/b',title:'A',state:'blocked'}]);
  assert.equal(entries.length,1);
  assert.equal(entries[0].permittedAction.href,'/workspace/task-workspaces?task=a%2Fb');
});

test('review acknowledgement persists with revision CAS and issues no execution mutation', async () => {
  const { loadAttentionReviews, acknowledgeAttentionReview } = await import('../app/lib/attention-inbox.ts');
  let session;
  const requests = [];
  const fetchImpl = async (url, options) => {
    requests.push({url,options});
    if (!options) return Response.json({sessions: session ? [session] : []});
    const body = JSON.parse(options.body);
    assert.equal(body.expected_state_revision,session?.state.revision ?? 0);
    session = {company_id:'company',session_key:'attention-review:human',state:body.state};
    return Response.json({session});
  };
  const initial = await loadAttentionReviews('', 'company','attention-review:human',fetchImpl);
  await acknowledgeAttentionReview('', 'company','attention-review:human',initial,'task:done',fetchImpl);
  assert.deepEqual((await loadAttentionReviews('', 'company','attention-review:human',fetchImpl)).reviewed,['task:done']);
  assert.equal(requests.filter(r=>r.options).length,1);
  assert.ok(requests.every(r=>r.url.endsWith('/thread-sessions')));
});

test('a new completed run returns to review after an older run was acknowledged', () => {
  const task = {kind:'task',id:'task',title:'Result',state:'done'};
  const old = projectAttentionInbox([{...task,reviewVersion:'run-one'}])[0];
  const next = projectAttentionInbox([{...task,reviewVersion:'run-two'}])[0];
  assert.notEqual(old.key,next.key);
});
test('a stale review save refuses overwrite and does not change current state', async () => {
  const { acknowledgeAttentionReview } = await import('../app/lib/attention-inbox.ts');
  const current = {revision:1,reviewed:['task:old']};
  await assert.rejects(acknowledgeAttentionReview('', 'company','attention-review:human',current,'task:new',async () => Response.json({error:'stale'}, {status:409})),/changed in another window/);
  assert.deepEqual(current,{revision:1,reviewed:['task:old']});
});
