import assert from 'node:assert/strict';
import test from 'node:test';
import {
  ExecutionEvidenceStore,
  type ExecutionEvidence,
} from './execution-evidence.js';

const runFacts = { schema: 'hsm.executor_execution_evidence.v2', outcome: { status: 'succeeded' }, cleanup: 'unspecified', phase: 'finished' };
const knownSuccess = { outcome: { status: 'succeeded' }, cleanup: 'unspecified', success: true };
const knownFailure = { outcome: { status: 'failed' }, cleanup: 'unspecified', success: false };

function finish(store: ExecutionEvidenceStore, executionId: string, token: string): ExecutionEvidence {
  return store.finish(executionId, token);
}

test('records host-observed tool outcomes without inspecting stdout', () => {
  const store = new ExecutionEvidenceStore();
  const scope = store.begin('exec-tools');

  store.recordToolResult('exec-tools', scope.token, 'company_list_tasks', 'company_os', { status: 'succeeded' });
  store.recordToolResult('exec-tools', scope.token, 'company_update_task', 'company_os', { status: 'failed' });

  assert.deepEqual(finish(store, 'exec-tools', scope.token), {
    ...runFacts,
    toolResults: [
      { tool: 'company_list_tasks', source: 'company_os', ...knownSuccess },
      { tool: 'company_update_task', source: 'company_os', ...knownFailure },
    ],
  });
});

test('records one structured terminal summary at the host boundary', () => {
  const store = new ExecutionEvidenceStore();
  let aborted = false;
  const scope = store.begin('exec-done', () => {
    aborted = true;
  });

  store.recordTerminal('exec-done', scope.token, 'Shipped the verified fix.');
  assert.equal(aborted, true, 'host terminal must synchronously abort the owned execution');

  assert.deepEqual(finish(store, 'exec-done', scope.token), {
    ...runFacts,
    toolResults: [],
    terminal: { summary: 'Shipped the verified fix.' },
  });
});

test('rejects terminal records when the backend cannot be host-terminated', () => {
  const store = new ExecutionEvidenceStore();
  const scope = store.begin('exec-unsupported-terminal', null);

  assert.throws(
    () => store.recordTerminal('exec-unsupported-terminal', scope.token, 'Unsafe terminal'),
    /host termination is unsupported/,
  );
});

test('rejects duplicate active execution ids instead of mixing evidence', () => {
  const store = new ExecutionEvidenceStore();
  store.begin('exec-duplicate');

  assert.throws(() => store.begin('exec-duplicate'), /already active/);
});

test('rejects stale or forged execution tokens', () => {
  const store = new ExecutionEvidenceStore();
  const scope = store.begin('exec-token');

  assert.throws(
    () => store.recordToolResult('exec-token', `${scope.token}-forged`, 'company_list_tasks', 'company_os', { status: 'succeeded' }),
    /invalid execution evidence scope/,
  );
});

test('authorizes metadata only for an active exact execution capability', () => {
  const store = new ExecutionEvidenceStore();
  const scope = store.begin('exec-metadata');
  assert.doesNotThrow(() => store.authorize('exec-metadata', scope.token));
  assert.equal(store.isActive('exec-metadata'), true);
  assert.throws(() => store.authorize('exec-metadata', 'forged'), /invalid execution evidence scope/);
  store.finish('exec-metadata', scope.token);
  assert.equal(store.isActive('exec-metadata'), false);
  assert.throws(() => store.authorize('exec-metadata', scope.token), /invalid execution evidence scope/);
});

test('rejects tool activity and a second terminal after terminalization', () => {
  const store = new ExecutionEvidenceStore();
  const scope = store.begin('exec-final');
  store.recordTerminal('exec-final', scope.token, 'Final answer');

  assert.throws(
    () => store.recordToolResult('exec-final', scope.token, 'company_list_tasks', 'company_os', { status: 'succeeded' }),
    /already terminal/,
  );
  assert.throws(
    () => store.recordTerminal('exec-final', scope.token, 'Replacement answer'),
    /already terminal/,
  );
});

test('terminal and finish cannot overtake an in-flight tool call', () => {
  const store = new ExecutionEvidenceStore();
  const scope = store.begin('exec-in-flight');
  store.beginToolCall('exec-in-flight', scope.token, 'company_update_task');

  assert.throws(
    () => store.recordTerminal('exec-in-flight', scope.token, 'Premature answer'),
    /tool call.*in flight/,
  );
  assert.throws(
    () => store.finish('exec-in-flight', scope.token),
    /tool call.*in flight/,
  );

  store.finishToolCall('exec-in-flight', scope.token, 'company_update_task', 'company_os', { status: 'succeeded' });
  store.recordTerminal('exec-in-flight', scope.token, 'Verified answer');
  assert.deepEqual(store.finish('exec-in-flight', scope.token), {
    ...runFacts,
    toolResults: [{ tool: 'company_update_task', source: 'company_os', ...knownSuccess }],
    terminal: { summary: 'Verified answer' },
  });
});

test('terminal summary must contain operator-visible text', () => {
  const store = new ExecutionEvidenceStore();
  const scope = store.begin('exec-empty-terminal');

  assert.throws(
    () => store.recordTerminal('exec-empty-terminal', scope.token, '   '),
    /terminal summary is empty/,
  );
});

test('bounds tool records and terminal summary size', () => {
  const store = new ExecutionEvidenceStore({ maxToolResults: 2, maxSummaryChars: 5 });
  const scope = store.begin('exec-bounds');
  store.recordToolResult('exec-bounds', scope.token, 'one', 'company_os', { status: 'succeeded' });
  store.recordToolResult('exec-bounds', scope.token, 'two', 'company_os', { status: 'succeeded' });

  assert.throws(
    () => store.recordToolResult('exec-bounds', scope.token, 'three', 'company_os', { status: 'succeeded' }),
    /tool result limit/,
  );
  assert.throws(
    () => store.recordTerminal('exec-bounds', scope.token, '123456'),
    /terminal summary exceeds/,
  );
});

test('a finished execution without cleanup finality cannot grant a fresh capability', () => {
  const store = new ExecutionEvidenceStore();
  const first = store.begin('exec-reuse');
  store.recordToolResult('exec-reuse', first.token, 'company_list_tasks', 'company_os', { status: 'succeeded' });
  assert.equal(store.finish('exec-reuse', first.token).toolResults.length, 1);

  assert.throws(() => store.begin('exec-reuse'), /reconciliation required/);
});

test('persists a runtime-confirmed sandbox attestation into finished and reloadable evidence', () => {
  const store = new ExecutionEvidenceStore();
  const attestation = { mechanism: 'seatbelt', profile: 'code-mode', enforced: true } as const;
  const scope = store.begin('exec-sandbox');
  store.recordSandbox('exec-sandbox', scope.token, attestation);
  store.recordToolResult('exec-sandbox', scope.token, 'company_list_tasks', 'company_os', { status: 'succeeded' });
  const expected = {
    ...runFacts,
    toolResults: [{ tool: 'company_list_tasks', source: 'company_os', ...knownSuccess }],
    sandbox: { mechanism: 'seatbelt', profile: 'code-mode', enforced: true },
  };
  assert.deepEqual(finish(store, 'exec-sandbox', scope.token), expected);
  assert.deepEqual(store.get('exec-sandbox'), expected);
});

test('sandbox evidence is host-owned, single-assignment, and returned by copy', () => {
  const store = new ExecutionEvidenceStore();
  const scope = store.begin('exec-sandbox-owned');
  const sandbox = { mechanism: 'landlock-seccomp', profile: 'read-only', enforced: true } as const;
  store.recordSandbox('exec-sandbox-owned', scope.token, sandbox);
  assert.throws(
    () => store.recordSandbox('exec-sandbox-owned', scope.token, sandbox),
    /sandbox already recorded/,
  );
  store.finish('exec-sandbox-owned', scope.token);
  const loaded = store.get('exec-sandbox-owned');
  assert.ok(loaded?.sandbox);
  loaded.sandbox.enforced = false;
  assert.equal(store.get('exec-sandbox-owned')?.sandbox?.enforced, true);
});

test('omits the sandbox field when no attestation is supplied', () => {
  const store = new ExecutionEvidenceStore();
  const scope = store.begin('exec-no-sandbox');
  assert.deepEqual(finish(store, 'exec-no-sandbox', scope.token), { ...runFacts, toolResults: [] });
});

test('bounds retained completed evidence and refreshes a resumed execution id', () => {
  const store = new ExecutionEvidenceStore({ maxCompleted: 2 });
  for (const executionId of ['exec-oldest', 'exec-resumed', 'exec-newest']) {
    const scope = store.begin(executionId);
    // These empty scopes own no external work or cleanup resources.
    store.finish(executionId, scope.token, { outcome: { status: 'succeeded' }, cleanup: 'not_required', phase: 'finished' });
  }
  assert.equal(store.get('exec-oldest'), undefined);
  assert.deepEqual(store.get('exec-resumed'), { ...runFacts, cleanup: 'not_required', toolResults: [] });

  const resumed = store.begin('exec-resumed');
  store.recordSandbox('exec-resumed', resumed.token, {
    mechanism: 'landlock-seccomp',
    profile: 'read-only',
    enforced: true,
  });
  store.finish('exec-resumed', resumed.token);
  assert.deepEqual(store.get('exec-resumed')?.sandbox, {
    mechanism: 'landlock-seccomp',
    profile: 'read-only',
    enforced: true,
  });
});

test('legacy boolean reports stay unverified and cannot authorize continuation or terminal', () => {
  for (const reported of [true, false]) {
    const store = new ExecutionEvidenceStore();
    const scope = store.begin('legacy');
    store.recordToolResult('legacy', scope.token, 'charge', 'provider', reported);
    assert.throws(() => store.beginToolCall('legacy', scope.token, 'again'), /reconciliation required/);
    assert.throws(() => store.recordTerminal('legacy', scope.token, 'done'), /reconciliation required/);
    const result = store.finish('legacy', scope.token);
    assert.deepEqual(result.toolResults[0]?.outcome, { status: 'legacy_unverified', reported_success: reported });
    assert.equal(result.outcome.status, 'unknown');
    assert.throws(() => store.begin('legacy'), /reconciliation required/);
  }
});

test('known failure retains its outcome and the compatibility success cannot be mutated', () => {
  const store = new ExecutionEvidenceStore();
  const scope = store.begin('known-failure');
  store.recordToolResult('known-failure', scope.token, 'declined', 'provider', { status: 'failed' }, 'not_required');
  const record = store.finish('known-failure', scope.token).toolResults[0]!;
  assert.deepEqual(record.outcome, { status: 'failed' });
  assert.equal(record.success, false);
  assert.throws(() => Object.assign(record, { success: true }), TypeError);
  assert.throws(() => Object.assign(record.outcome, { status: 'succeeded' }), TypeError);
  assert.equal(store.get('known-failure')?.toolResults[0]?.success, false);
});

test('resolved history eviction never forgets an unresolved execution fence', () => {
  const store = new ExecutionEvidenceStore({ maxCompleted: 2 });
  const unknown = store.begin('unknown');
  store.interrupt('unknown', unknown.token);
  for (const executionId of ['known-one', 'known-two']) {
    const scope = store.begin(executionId);
    store.finish(executionId, scope.token, { outcome: { status: 'succeeded' }, cleanup: 'not_required', phase: 'finished' });
  }
  assert.equal(store.get('known-one'), undefined, 'only resolved history may be evicted');
  assert.equal(store.get('unknown')?.outcome.status, 'unknown');
  assert.throws(() => store.begin('unknown'), /reconciliation required/);
});

test('invalid uncertainty capacity configuration cannot disable bounded admission', () => {
  for (const maxCompleted of [0, -1, 0.5, Number.NaN, Number.POSITIVE_INFINITY]) {
    assert.throws(() => new ExecutionEvidenceStore({ maxCompleted }), /invalid.*capacity/);
  }
});

test('every reserved active execution can seal uncertainty without losing another fence', () => {
  const store = new ExecutionEvidenceStore({ maxCompleted: 2 });
  const first = store.begin('first-active');
  const second = store.begin('second-active');
  store.interrupt('second-active', second.token);
  store.interrupt('first-active', first.token);
  assert.equal(store.get('first-active')?.outcome.status, 'unknown');
  assert.equal(store.get('second-active')?.outcome.status, 'unknown');
  assert.throws(() => store.begin('third'), /evidence capacity/);
});
