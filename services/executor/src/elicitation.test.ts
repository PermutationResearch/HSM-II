import assert from 'node:assert/strict';
import test from 'node:test';
import {
  ELICITATION_TTL_MS,
  clearElicitationState,
  checkElicitResponse,
  getPendingElicitation,
  isElicitAction,
  prepareElicitResume,
  storeElicitResponse,
  storePendingElicitation,
  sweepExpired,
} from './elicitation.js';

function interaction(executionId: string) {
  return {
    executionId,
    mode: 'confirm' as const,
    message: 'Continue?',
  };
}

test('resume accepts either a direct response or a previously proxied response', () => {
  const directId = 'exec-resume-direct';
  storePendingElicitation(directId, interaction(directId));
  assert.equal(prepareElicitResume(directId, { action: 'accept' }), true);
  assert.deepEqual(checkElicitResponse(directId), {
    status: 'answered',
    response: { action: 'accept', content: undefined },
  });

  const proxiedId = 'exec-resume-proxied';
  storePendingElicitation(proxiedId, interaction(proxiedId));
  assert.equal(storeElicitResponse(proxiedId, { action: 'decline' }), true);
  assert.equal(prepareElicitResume(proxiedId, { action: 'accept' }), true);
  assert.deepEqual(checkElicitResponse(proxiedId), {
    status: 'answered',
    response: { action: 'decline', content: undefined },
  });

  assert.equal(prepareElicitResume('exec-never-pending', { action: 'accept' }), false);
  clearElicitationState(directId);
  clearElicitationState(proxiedId);
});

test('elicitation actions are runtime validated', () => {
  assert.equal(isElicitAction('accept'), true);
  assert.equal(isElicitAction('decline'), true);
  assert.equal(isElicitAction('cancel'), true);
  assert.equal(isElicitAction('reject'), false);
  assert.equal(isElicitAction('respond'), false);
  assert.equal(isElicitAction(undefined), false);
});

test('expiry reports execution ids so saved reruns and scoped sources can be reaped', () => {
  const executionId = 'exec-expired-elicitation';
  storePendingElicitation(executionId, interaction(executionId));
  const pending = getPendingElicitation(executionId);
  assert.ok(pending);
  const expiry = pending.storedAt + ELICITATION_TTL_MS;
  assert.deepEqual(sweepExpired(expiry), []);
  assert.deepEqual(sweepExpired(expiry + 1), [executionId]);
  assert.equal(getPendingElicitation(executionId), undefined);
  assert.deepEqual(checkElicitResponse(executionId), { status: 'needs_response' });
});
