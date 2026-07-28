import assert from 'node:assert/strict';
import test from 'node:test';
import {
  ExecutionEvidenceStore,
  type ExecutionEvidence,
} from './execution-evidence.js';

function finish(store: ExecutionEvidenceStore, executionId: string, token: string): ExecutionEvidence {
  return store.finish(executionId, token);
}

test('records host-observed tool outcomes without inspecting stdout', () => {
  const store = new ExecutionEvidenceStore();
  const scope = store.begin('exec-tools');

  store.recordToolResult('exec-tools', scope.token, 'company_list_tasks', 'company_os', true);
  store.recordToolResult('exec-tools', scope.token, 'company_update_task', 'company_os', false);

  assert.deepEqual(finish(store, 'exec-tools', scope.token), {
    toolResults: [
      { tool: 'company_list_tasks', source: 'company_os', success: true },
      { tool: 'company_update_task', source: 'company_os', success: false },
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
    () => store.recordToolResult('exec-token', `${scope.token}-forged`, 'company_list_tasks', 'company_os', true),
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
    () => store.recordToolResult('exec-final', scope.token, 'company_list_tasks', 'company_os', true),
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

  store.finishToolCall('exec-in-flight', scope.token, 'company_update_task', 'company_os', true);
  store.recordTerminal('exec-in-flight', scope.token, 'Verified answer');
  assert.deepEqual(store.finish('exec-in-flight', scope.token), {
    toolResults: [{ tool: 'company_update_task', source: 'company_os', success: true }],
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
  store.recordToolResult('exec-bounds', scope.token, 'one', 'company_os', true);
  store.recordToolResult('exec-bounds', scope.token, 'two', 'company_os', true);

  assert.throws(
    () => store.recordToolResult('exec-bounds', scope.token, 'three', 'company_os', true),
    /tool result limit/,
  );
  assert.throws(
    () => store.recordTerminal('exec-bounds', scope.token, '123456'),
    /terminal summary exceeds/,
  );
});

test('reusing a finished execution id starts with fresh evidence', () => {
  const store = new ExecutionEvidenceStore();
  const first = store.begin('exec-reuse');
  store.recordToolResult('exec-reuse', first.token, 'company_list_tasks', 'company_os', true);
  assert.equal(store.finish('exec-reuse', first.token).toolResults.length, 1);

  const second = store.begin('exec-reuse');
  assert.deepEqual(store.finish('exec-reuse', second.token), { toolResults: [] });
});

test('persists a runtime-confirmed sandbox attestation into finished and reloadable evidence', () => {
  const store = new ExecutionEvidenceStore();
  const attestation = { mechanism: 'seatbelt', profile: 'code-mode', enforced: true } as const;
  const scope = store.begin('exec-sandbox');
  store.recordSandbox('exec-sandbox', scope.token, attestation);
  store.recordToolResult('exec-sandbox', scope.token, 'company_list_tasks', 'company_os', true);
  const expected = {
    toolResults: [{ tool: 'company_list_tasks', source: 'company_os', success: true }],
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
  assert.deepEqual(finish(store, 'exec-no-sandbox', scope.token), { toolResults: [] });
});

test('bounds retained completed evidence and refreshes a resumed execution id', () => {
  const store = new ExecutionEvidenceStore({ maxCompleted: 2 });
  for (const executionId of ['exec-oldest', 'exec-resumed', 'exec-newest']) {
    const scope = store.begin(executionId);
    store.finish(executionId, scope.token);
  }
  assert.equal(store.get('exec-oldest'), undefined);
  assert.deepEqual(store.get('exec-resumed'), { toolResults: [] });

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
