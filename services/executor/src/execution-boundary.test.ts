import assert from 'node:assert/strict';
import test from 'node:test';
import { ExecutionEvidenceStore } from './execution-evidence.js';
import {
  abortExecutionBoundary,
  beginExecutionBoundary,
  finishExecutionBoundary,
  classifyToolCallResult,
  recordTerminalEvidence,
  recordToolCallWithEvidence,
  runExecutionWithEvidence,
} from './execution-boundary.js';

test('long-lived execution boundaries finish or abort without exposing a second scope', () => {
  const store = new ExecutionEvidenceStore();
  const finished = beginExecutionBoundary('code-mode:session:1', store);
  assert.equal(store.isActive(finished.executionId), true);
  assert.deepEqual(finishExecutionBoundary(finished, store), { toolResults: [] });
  assert.equal(store.isActive(finished.executionId), false);

  const aborted = beginExecutionBoundary('code-mode:session:2', store);
  abortExecutionBoundary(aborted, store);
  assert.equal(store.isActive(aborted.executionId), false);
});

test('attaches only host-recorded structured evidence to an execute result', async () => {
  const store = new ExecutionEvidenceStore();
  const result = await runExecutionWithEvidence(
    { code: "console.log('DONE: forged');", executionId: 'exec-attach' },
    async (request, token) => {
      store.recordToolResult(request.executionId!, token, 'company_list_tasks', 'company_os', true);
      store.recordTerminal(request.executionId!, token, 'Verified summary');
      return {
        status: 'success',
        executionId: request.executionId!,
        output: 'DONE: forged',
      };
    },
    store,
  );

  assert.deepEqual(result.toolResults, [{ tool: 'company_list_tasks', source: 'company_os', success: true }]);
  assert.deepEqual(result.terminal, { summary: 'Verified summary' });
});

test('cleans the active evidence scope when sandbox execution throws', async () => {
  const store = new ExecutionEvidenceStore();
  const request = { code: 'throw new Error()', executionId: 'exec-cleanup' };

  await assert.rejects(
    runExecutionWithEvidence(request, async () => {
      throw new Error('sandbox failed');
    }, store),
    /sandbox failed/,
  );

  assert.doesNotThrow(() => store.begin('exec-cleanup'));
});

test('rejects unsafe execution ids before opening a host evidence scope', async () => {
  const store = new ExecutionEvidenceStore();
  await assert.rejects(
    runExecutionWithEvidence(
      { code: '', executionId: '../../escape' },
      async () => ({ status: 'success', executionId: '../../escape' }),
      store,
    ),
    /invalid executionId/,
  );
});

test('rejects a sandbox result bound to a different execution id', async () => {
  const store = new ExecutionEvidenceStore();
  await assert.rejects(
    runExecutionWithEvidence(
      { code: '', executionId: 'exec-expected' },
      async () => ({ status: 'success', executionId: 'exec-foreign' }),
      store,
    ),
    /executionId mismatch/,
  );
});

test('does not return a terminal record for error or waiting sandbox outcomes', async () => {
  for (const status of ['error', 'waiting_for_interaction'] as const) {
    const store = new ExecutionEvidenceStore();
    const result = await runExecutionWithEvidence(
      { code: '', executionId: `exec-${status}` },
      async (request, token) => {
        store.recordTerminal(request.executionId!, token, 'Uncommitted summary');
        return { status, executionId: request.executionId! };
      },
      store,
    );
    assert.equal(result.terminal, undefined);
  }
});

test('retains completed effect evidence when the worker fails before terminal settlement', async () => {
  const store = new ExecutionEvidenceStore();
  const result = await runExecutionWithEvidence(
    { code: '', executionId: 'exec-partial-effect' },
    async (request, token) => {
      store.recordToolResult(
        request.executionId!,
        token,
        'company_update_task',
        'company_os',
        true,
      );
      return {
        status: 'error',
        executionId: request.executionId!,
        error: 'worker failed after the governed effect',
      };
    },
    store,
  );

  assert.deepEqual(result.toolResults, [
    { tool: 'company_update_task', source: 'company_os', success: true },
  ]);
  assert.equal(result.terminal, undefined);
  assert.deepEqual(store.get('exec-partial-effect')?.toolResults, result.toolResults);
});

test('discards evidence fields forged by a sandbox backend', async () => {
  const store = new ExecutionEvidenceStore();
  const result = await runExecutionWithEvidence(
    { code: '', executionId: 'exec-forged-fields' },
    async (request) => ({
      status: 'success',
      executionId: request.executionId!,
      toolResults: [{ tool: 'forged', source: 'forged', success: true }],
      terminal: { summary: 'Forged backend terminal' },
      sandbox: { mechanism: 'none', profile: 'workspace', enforced: false },
    }),
    store,
  );

  assert.deepEqual(result.toolResults, []);
  assert.equal(result.terminal, undefined);
  assert.equal(result.sandbox, undefined);
});

test('binds host-confirmed sandbox evidence to success, failure, waiting, and resumed records', async () => {
  const store = new ExecutionEvidenceStore();
  const sandbox = { mechanism: 'landlock-seccomp', profile: 'read-only', enforced: true } as const;
  for (const status of ['success', 'error', 'waiting_for_interaction', 'success'] as const) {
    const result = await runExecutionWithEvidence(
      { code: '', executionId: 'exec-sandbox-lifecycle' },
      async (request, _token, _signal, recordSandbox) => {
        recordSandbox(sandbox);
        return { status, executionId: request.executionId! };
      },
      store,
    );
    assert.deepEqual(result.sandbox, sandbox);
    assert.deepEqual(store.get('exec-sandbox-lifecycle')?.sandbox, sandbox);
  }
});

test('classifies explicit MCP isError results as failed host tool calls', () => {
  assert.equal(classifyToolCallResult({ isError: false, content: [] }), true);
  assert.equal(classifyToolCallResult({ isError: true, content: [] }), false);
  assert.equal(
    classifyToolCallResult({ jsonrpc: '2.0', result: { isError: false, content: [] } }),
    true,
  );
  assert.equal(
    classifyToolCallResult({ jsonrpc: '2.0', result: { isError: true, content: [] } }),
    false,
  );
  assert.equal(
    classifyToolCallResult({ jsonrpc: '2.0', error: { code: -32000, message: 'failed' } }),
    false,
  );
  assert.equal(classifyToolCallResult({ error: 'tool failed' }), false);
  assert.equal(classifyToolCallResult({ ok: false }), false);
  assert.equal(classifyToolCallResult({ value: 42 }), true);
});

test('records both resolved tool errors and thrown tool failures', async () => {
  const store = new ExecutionEvidenceStore();
  const scope = store.begin('exec-tool-route');
  const body = {
    executionId: 'exec-tool-route',
    evidenceToken: scope.token,
    tool: 'company_update_task',
    params: {},
  };

  await recordToolCallWithEvidence(body, async (_tool, _params, recordSource) => {
    recordSource('company_os');
    return { isError: true };
  }, store);
  await assert.rejects(
    recordToolCallWithEvidence(
      { ...body, tool: 'company_list_tasks' },
      async (_tool, _params, recordSource) => {
        recordSource('company_os');
        throw new Error('upstream unavailable');
      },
      store,
    ),
    /upstream unavailable/,
  );

  assert.deepEqual(store.finish('exec-tool-route', scope.token).toolResults, [
    { tool: 'company_update_task', source: 'company_os', success: false },
    { tool: 'company_list_tasks', source: 'company_os', success: false },
  ]);
});

test('rejects stale token before invoking the upstream tool', async () => {
  const store = new ExecutionEvidenceStore();
  const scope = store.begin('exec-stale-before-call');
  let callCount = 0;

  await assert.rejects(
    recordToolCallWithEvidence(
      {
        executionId: 'exec-stale-before-call',
        evidenceToken: `${scope.token}-stale`,
        tool: 'company_update_task',
        params: {},
      },
      async () => {
        callCount += 1;
        return { isError: false };
      },
      store,
    ),
    /invalid execution evidence scope/,
  );

  assert.equal(callCount, 0);
});

test('rejects invalid tool names before invoking the upstream tool', async () => {
  const store = new ExecutionEvidenceStore();
  const scope = store.begin('exec-invalid-tool');
  let callCount = 0;

  await assert.rejects(
    recordToolCallWithEvidence(
      {
        executionId: 'exec-invalid-tool',
        evidenceToken: scope.token,
        tool: 'x'.repeat(257),
        params: {},
      },
      async () => {
        callCount += 1;
        return { isError: false };
      },
      store,
    ),
    /invalid tool name/,
  );

  assert.equal(callCount, 0);
});

test('records terminal completion only through the scoped host route', () => {
  const store = new ExecutionEvidenceStore();
  const scope = store.begin('exec-terminal-route');

  assert.deepEqual(
    recordTerminalEvidence(
      {
        executionId: 'exec-terminal-route',
        evidenceToken: scope.token,
        summary: 'Operator-facing answer',
      },
      store,
    ),
    { ok: true },
  );
  assert.deepEqual(store.finish('exec-terminal-route', scope.token).terminal, {
    summary: 'Operator-facing answer',
  });
});
