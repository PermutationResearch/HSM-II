import assert from 'node:assert/strict';
import test from 'node:test';

import {
  buildDialogueForkRequest,
  buildDialogueIngestRequest,
  buildDialogueRewindRequest,
  buildSessionProjectionRequest,
  dialogueTurnId,
} from './session_bridge.js';
import type { HostModelBinding } from './types.js';

const context = {
  task_id: 'task-1',
  company_id: '11111111-1111-4111-8111-111111111111',
  run_id: '22222222-2222-4222-8222-222222222222',
  session_id: 'claude-session',
  host_model_binding: {
    schema: 'hsm.company_os.host_model_binding.v1',
    provider: 'claude',
    model: 'claude-opus-5',
    effective_model: 'claude-opus-5',
    source: 'claude_host',
    attestation: { authority: 'claude', reference: 'sha256:host' },
    fallback_policy: 'deny',
  } satisfies HostModelBinding,
};

const projection = {
  session: { session_id: 'company-session' },
  checkpoints: { snapshots: [], vcs_rewind_points: [] },
  receipts: { event_ids: [] },
};

const headers = {
  Authorization: 'Bearer test-bearer',
  'Content-Type': 'application/json',
  'x-hsm-principal-token': 'principal-token',
};

test('session bridge binds canonical run projection to authenticated Company OS route', () => {
  const request = buildSessionProjectionRequest(
    context,
    'http://company.test/',
    headers,
  );
  assert.ok(request);
  assert.equal(
    request.url,
    'http://company.test/api/company/companies/11111111-1111-4111-8111-111111111111/agent-runs/22222222-2222-4222-8222-222222222222/session',
  );
  assert.equal(request.headers.Authorization, 'Bearer test-bearer');
});

test('dialogue ingest is deterministic, model-bound, and uses the server session identity', () => {
  const first = buildDialogueIngestRequest(
    context,
    'operator prompt',
    'assistant result',
    projection,
    'http://company.test',
    headers,
  );
  const second = buildDialogueIngestRequest(
    context,
    'operator prompt',
    'assistant result',
    projection,
    'http://company.test',
    headers,
  );
  assert.ok(first && second && first.body && second.body);
  assert.equal(first.url.endsWith('/dialogue/sessions/company-session/ingest'), true);
  assert.deepEqual(first.body, second.body);
  assert.equal(first.body.provider, 'claude');
  assert.equal(first.body.model, 'claude-opus-5');
  assert.equal(first.body.actor, 'claude_harness');
  assert.equal(first.body.turn_id, dialogueTurnId(context, 'operator prompt', 'assistant result'));
});

test('fork and rewind route through canonical dialogue operations and fail closed without auth', () => {
  const rewind = buildDialogueRewindRequest(
    context,
    'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa',
    projection,
    'http://company.test',
    headers,
  );
  const fork = buildDialogueForkRequest(
    context,
    'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa',
    'claude-fork-1',
    projection,
    'http://company.test',
    headers,
  );
  assert.ok(rewind && fork && rewind.body && fork.body);
  assert.match(rewind.url, /\/dialogue\/sessions\/company-session\/rewind$/);
  assert.deepEqual(fork.body, {
    event_id: 'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa',
    new_session_id: 'claude-fork-1',
    actor: 'claude_harness',
  });
  assert.equal(
    buildDialogueForkRequest(context, 'event', 'company-session', projection, 'http://company.test', headers),
    null,
  );
  assert.equal(buildDialogueRewindRequest(context, 'event', projection, 'http://company.test', null), null);
  assert.equal(
    buildDialogueIngestRequest(
      context,
      'operator prompt',
      'assistant result',
      undefined,
      'http://company.test',
      headers,
    ),
    null,
    'ingest must not fall back to an unverified provider session id',
  );
});
