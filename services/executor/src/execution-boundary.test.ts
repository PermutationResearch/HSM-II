import assert from 'node:assert/strict';
import test from 'node:test';
import { ExecutionEvidenceStore } from './execution-evidence.js';
const runFacts = { schema: 'hsm.executor_execution_evidence.v2', outcome: { status: 'succeeded' }, cleanup: 'unspecified', phase: 'finished' };
const knownSuccess = { outcome: { status: 'succeeded' }, cleanup: 'unspecified', success: true };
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
  assert.deepEqual(finishExecutionBoundary(finished, store), { ...runFacts, toolResults: [] });
  assert.equal(store.isActive(finished.executionId), false);

  const aborted = beginExecutionBoundary('code-mode:session:2', store);
  abortExecutionBoundary(aborted, store);
  assert.equal(store.isActive(aborted.executionId), false);
});

test('attaches only host-recorded structured evidence to an execute result', async () => {
  const store = new ExecutionEvidenceStore();
  const result = await runExecutionWithEvidence(
    { code: "console.log('DONE: forged');", executionId: 'exec-attach' },
    async (request, token, _signal, _sandbox, cleanup) => {
      store.recordToolResult(request.executionId!, token, 'company_list_tasks', 'company_os', { status: 'succeeded' }, 'not_required');
      store.recordTerminal(request.executionId!, token, 'Verified summary');
      cleanup('confirmed');
      return {
        status: 'success',
        executionId: request.executionId!,
        output: 'DONE: forged',
      };
    },
    store,
  );

  assert.deepEqual(result.toolResults, [{ tool: 'company_list_tasks', source: 'company_os', ...knownSuccess, cleanup: 'not_required' }]);
  assert.deepEqual(result.terminal, { summary: 'Verified summary' });
});

test('cleans the active evidence scope when sandbox execution throws', async () => {
  const store = new ExecutionEvidenceStore();
  const request = { code: 'throw new Error()', executionId: 'exec-cleanup' };

  const result = await runExecutionWithEvidence(request, async () => {
      throw new Error('sandbox failed');
    }, store);
  assert.equal(result.status, 'error');
  assert.equal(result.error, 'sandbox failed');
  assert.deepEqual(result.executionEvidence?.outcome, { status: 'unknown' });
  assert.equal(result.executionEvidence?.cleanup, 'unconfirmed');
  assert.deepEqual(result.toolResults, []);
  assert.equal(store.isActive('exec-cleanup'), false);
  assert.throws(() => store.begin('exec-cleanup'), /reconciliation required/);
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
  const result = await runExecutionWithEvidence(
      { code: '', executionId: 'exec-expected' },
      async () => ({ status: 'success', executionId: 'exec-foreign' }),
      store,
    );
  assert.equal(result.executionId, 'exec-expected');
  assert.equal(result.status, 'error');
  assert.match(result.error ?? '', /executionId mismatch/);
  assert.equal(store.get('exec-foreign'), undefined);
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
        { status: 'succeeded' },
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
    { tool: 'company_update_task', source: 'company_os', ...knownSuccess },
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
      executionEvidence: { schema: 'hsm.executor_execution_evidence.v2', outcome: { status: 'succeeded' }, cleanup: 'confirmed', phase: 'finished' },
    }),
    store,
  );

  assert.deepEqual(result.toolResults, []);
  assert.equal(result.terminal, undefined);
  assert.equal(result.sandbox, undefined);
  assert.equal(result.executionEvidence?.cleanup, 'unspecified');
});

test('binds host-confirmed sandbox evidence to success, failure, waiting, and resumed records', async () => {
  const store = new ExecutionEvidenceStore();
  const sandbox = { mechanism: 'landlock-seccomp', profile: 'read-only', enforced: true } as const;
  for (const status of ['success', 'error', 'waiting_for_interaction', 'success'] as const) {
    const result = await runExecutionWithEvidence(
      { code: '', executionId: 'exec-sandbox-lifecycle' },
      async (request, _token, _signal, recordSandbox, cleanup) => {
        recordSandbox(sandbox);
        cleanup('confirmed');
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
    { tool: 'company_update_task', source: 'company_os', success: false, outcome: { status: 'failed' }, cleanup: 'unspecified' },
    { tool: 'company_list_tasks', source: 'company_os', success: false, outcome: { status: 'unknown' }, cleanup: 'unspecified' },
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

test('an effect followed by provider throw is unknown and blocks further dispatch and terminal', async () => {
  const store = new ExecutionEvidenceStore();
  const scope = store.begin('exec-unknown-effect');
  const body = { executionId: 'exec-unknown-effect', evidenceToken: scope.token, tool: 'charge', params: {} };
  const original = new Error('connection lost after effect');
  let effects = 0;
  await assert.rejects(recordToolCallWithEvidence(body, async () => {
    effects += 1;
    throw original;
  }, store), error => error === original);
  await assert.rejects(recordToolCallWithEvidence(body, async () => {
    effects += 1;
    return { ok: true };
  }, store), /reconciliation required/);
  assert.throws(() => store.recordTerminal(body.executionId, scope.token, 'done'), /reconciliation required/);
  const evidence = store.finish(body.executionId, scope.token);
  assert.equal(effects, 1);
  assert.deepEqual(evidence.toolResults[0]?.outcome, { status: 'unknown' });
  assert.equal(evidence.toolResults[0]?.cleanup, 'unspecified');
  assert.equal(evidence.toolResults[0]?.success, false);
});

test('a worker exception returns original error with prior effect evidence instead of deleting it', async () => {
  const store = new ExecutionEvidenceStore();
  const result = await runExecutionWithEvidence({ code: '', executionId: 'exec-worker-threw' }, async (request, token) => {
    await recordToolCallWithEvidence({ executionId: request.executionId!, evidenceToken: token, tool: 'charge', params: {} },
      async () => ({ ok: true }), store);
    throw new Error('worker died after charge');
  }, store);
  assert.equal(result.status, 'error');
  assert.equal(result.error, 'worker died after charge');
  assert.equal(result.executionEvidence?.schema, 'hsm.executor_execution_evidence.v2');
  assert.deepEqual(result.executionEvidence?.outcome, { status: 'unknown' });
  assert.equal(result.executionEvidence?.cleanup, 'unconfirmed');
  assert.deepEqual(result.toolResults?.[0]?.outcome, { status: 'succeeded' });
  assert.equal(result.terminal, undefined);
  assert.deepEqual(store.get(result.executionId)?.toolResults, result.toolResults);
});

test('worker failure seals pending external work as unknown and tests join the late completion', async () => {
  const store = new ExecutionEvidenceStore();
  let release!: () => void;
  const barrier = new Promise<void>(resolve => { release = resolve; });
  let started!: () => void;
  const startedPromise = new Promise<void>(resolve => { started = resolve; });
  let pending!: Promise<unknown>;
  const result = await runExecutionWithEvidence({ code: '', executionId: 'exec-pending-failure' }, async (request, token) => {
    pending = recordToolCallWithEvidence({ executionId: request.executionId!, evidenceToken: token, tool: 'pending-charge', params: {} }, async () => {
      started();
      await barrier;
      return { ok: true };
    }, store);
    await startedPromise;
    throw new Error('worker gone while charge outcome is pending');
  }, store);
  // Own the external work even if an assertion fails; never leave a background test task.
  release();
  await pending.catch(() => {});
  assert.equal(result.error, 'worker gone while charge outcome is pending');
  assert.deepEqual(result.toolResults?.map(record => [record.tool, record.outcome, record.cleanup]),
    [['pending-charge', { status: 'unknown' }, 'unconfirmed']]);
  assert.deepEqual(store.get(result.executionId)?.toolResults, result.toolResults);
  assert.equal(store.isActive(result.executionId), false);
  assert.throws(() => store.begin(result.executionId), /reconciliation required/);
});

test('evidence finalization failure preserves the operation error and fences uncertain continuation', async () => {
  const store = new ExecutionEvidenceStore();
  const scope = store.begin('exec-finalization-error');
  const body = { executionId: 'exec-finalization-error', evidenceToken: scope.token, tool: 'charge', params: {} };
  const original = new Error('original provider refusal or connection failure');
  await assert.rejects(recordToolCallWithEvidence(body, async (_tool, _params, source) => {
    source(''); // Real store validation failure, no mocked internal finalizer.
    throw original;
  }, store), error => error === original);
  let calls = 0;
  await assert.rejects(recordToolCallWithEvidence(body, async () => { calls += 1; return {}; }, store), /reconciliation required/);
  assert.equal(calls, 0);
  assert.deepEqual(store.interrupt(body.executionId, scope.token).toolResults[0]?.outcome, { status: 'unknown' });
});

test('resolved MCP typed uncertainty is retained instead of becoming an ordinary failed tool', async () => {
  const store = new ExecutionEvidenceStore();
  const scope = store.begin('exec-resolved-unknown');
  const body = { executionId: 'exec-resolved-unknown', evidenceToken: scope.token, tool: 'remote-charge', params: {} };
  await recordToolCallWithEvidence(body, async () => ({ isError: true, structuredContent: {
    executionEvidence: { schema: 'hsm.executor_execution_evidence.v2', outcome: { status: 'unknown' }, cleanup: 'unconfirmed', phase: 'finished' },
  } }), store);
  assert.throws(() => store.recordTerminal(body.executionId, scope.token, 'done'), /reconciliation required/);
  const record = store.finish(body.executionId, scope.token).toolResults[0];
  assert.deepEqual(record?.outcome, { status: 'unknown' });
  assert.equal(record?.cleanup, 'unconfirmed');
});

test('only the trusted cleanup completion seam can authorize successful run completion', async () => {
  for (const cleanup of [undefined, 'confirmed', 'not_required'] as const) {
    const store = new ExecutionEvidenceStore();
    const result = await runExecutionWithEvidence({ code: '', executionId: `cleanup-${cleanup}` },
      async (request, _token, _signal, _sandbox, recordCleanup) => {
        if (cleanup) recordCleanup(cleanup);
        return { executionId: request.executionId!, status: 'success',
          executionEvidence: { schema: 'hsm.executor_execution_evidence.v2', outcome: { status: 'succeeded' }, cleanup: 'confirmed', phase: 'finished' } };
      }, store);
    assert.equal(result.status, cleanup ? 'success' : 'error');
    assert.equal(result.executionEvidence?.cleanup, cleanup ?? 'unspecified');
  }
});

test('contradictory and nested uncertain MCP evidence cannot authorize another dispatch', async () => {
  const facts = { schema: 'hsm.executor_execution_evidence.v2', outcome: { status: 'succeeded' }, cleanup: 'confirmed', phase: 'finished' };
  for (const response of [
    { isError: true, structuredContent: { executionEvidence: facts } },
    { structuredContent: { executionEvidence: facts, toolResults: [{ tool: 'charge', source: 'provider', success: false, outcome: { status: 'unknown' }, cleanup: 'unconfirmed' }] } },
    { structuredContent: { executionEvidence: facts, toolResults: [{ tool: 'charge', source: 'provider', success: true }] } },
    { structuredContent: { executionEvidence: facts, toolResults: 'malformed' } },
    { structuredContent: { executionEvidence: { ...facts, cleanup: 'unspecified' } } },
  ]) {
    const store = new ExecutionEvidenceStore();
    const scope = store.begin('contradictory-mcp');
    const body = { executionId: 'contradictory-mcp', evidenceToken: scope.token, tool: 'remote', params: {} };
    await recordToolCallWithEvidence(body, async () => response, store);
    await assert.rejects(recordToolCallWithEvidence(body, async () => { assert.fail('unsafe second dispatch'); }, store), /reconciliation required/);
    assert.equal(store.finish(body.executionId, scope.token).outcome.status, 'unknown');
  }
});

test('post-dispatch timeout preserves unknown outcome independently of confirmed cleanup', async () => {
  for (const throws of [false, true]) {
    const store = new ExecutionEvidenceStore();
    const result = await runExecutionWithEvidence({ code: '', executionId: 'timeout-cleaned' }, async (request, _token, _signal, _sandbox, cleanup) => {
      cleanup('confirmed');
      if (throws) throw new Error('provider timeout after effect');
      return { executionId: request.executionId!, status: 'error', exitCode: -1, error: 'provider timeout after effect' };
    }, store);
    assert.equal(result.status, 'error');
    assert.deepEqual(result.executionEvidence?.outcome, { status: 'unknown' });
    assert.equal(result.executionEvidence?.cleanup, 'confirmed');
    assert.equal(result.error, 'provider timeout after effect');
  }
});

test('cleanup completion rejects invalid duplicate and late attestations', async () => {
  for (const invalid of ['unconfirmed', 'unspecified', null, { toString: () => 'confirmed' }]) {
    const result = await runExecutionWithEvidence({ code: '', executionId: 'invalid-cleanup' }, async (request, _token, _signal, _sandbox, cleanup) => {
      cleanup(invalid as never);
      return { status: 'success', executionId: request.executionId! };
    }, new ExecutionEvidenceStore());
    assert.equal(result.status, 'error');
    assert.match(result.error ?? '', /invalid execution cleanup/);
  }
  let late!: (cleanup: 'confirmed' | 'not_required') => void;
  const store = new ExecutionEvidenceStore();
  const result = await runExecutionWithEvidence({ code: '', executionId: 'duplicate-cleanup' }, async (request, _token, _signal, _sandbox, cleanup) => {
    late = cleanup;
    cleanup('confirmed');
    cleanup('not_required');
    return { status: 'success', executionId: request.executionId! };
  }, store);
  assert.equal(result.status, 'error');
  assert.equal(result.executionEvidence?.cleanup, 'confirmed');
  assert.match(result.error ?? '', /already sealed or recorded/);
  assert.throws(() => late('confirmed'), /already sealed or recorded/);
});

test('successful callback with receipt failure cannot dispatch again or fabricate a second result', async () => {
  const store = new ExecutionEvidenceStore();
  const scope = store.begin('success-receipt-failure');
  const body = { executionId: 'success-receipt-failure', evidenceToken: scope.token, tool: 'charge', params: {} };
  await assert.rejects(recordToolCallWithEvidence(body, async (_tool, _params, source) => {
    source('');
    return { ok: true };
  }, store), /invalid source name/);
  await assert.rejects(recordToolCallWithEvidence(body, async () => { assert.fail('must not dispatch'); }, store), /reconciliation required/);
  const results = store.interrupt(body.executionId, scope.token).toolResults;
  assert.equal(results.length, 1);
  assert.equal(results[0]?.outcome.status, 'unknown');
  assert.equal(results[0]?.cleanup, 'unconfirmed');
});

test('empty or contradictory wrappers cannot shadow directly declared uncertainty', async () => {
  const unknownFacts = { schema: 'hsm.executor_execution_evidence.v2', outcome: { status: 'unknown' }, cleanup: 'unconfirmed', phase: 'finished' };
  const successFacts = { ...unknownFacts, outcome: { status: 'succeeded' }, cleanup: 'confirmed' };
  for (const response of [
    { executionEvidence: unknownFacts, structuredContent: {} },
    { executionEvidence: unknownFacts, result: {} },
    { executionEvidence: unknownFacts, structuredContent: { executionEvidence: successFacts } },
    { executionEvidence: successFacts, result: { executionEvidence: unknownFacts } },
  ]) {
    const store = new ExecutionEvidenceStore();
    const scope = store.begin('shadowed');
    const body = { executionId: 'shadowed', evidenceToken: scope.token, tool: 'remote', params: {} };
    await recordToolCallWithEvidence(body, async () => response, store);
    assert.throws(() => store.recordTerminal(body.executionId, scope.token, 'done'), /reconciliation required/);
    assert.equal(store.finish(body.executionId, scope.token).toolResults[0]?.outcome.status, 'unknown');
  }
});

test('confirmed worker cleanup cannot authorize success while tool cleanup remains unspecified', async () => {
  const store = new ExecutionEvidenceStore();
  const result = await runExecutionWithEvidence({ code: '', executionId: 'tool-cleanup-gap' }, async (request, token, _signal, _sandbox, cleanup) => {
    await recordToolCallWithEvidence({ executionId: request.executionId!, evidenceToken: token, tool: 'charge', params: {} }, async () => ({ ok: true }), store);
    cleanup('confirmed');
    return { status: 'success', executionId: request.executionId! };
  }, store);
  assert.equal(result.status, 'error');
  assert.equal(result.executionEvidence?.outcome.status, 'unknown');
  assert.equal(result.toolResults?.[0]?.outcome?.status, 'succeeded');
  assert.equal(result.toolResults?.[0]?.cleanup, 'unspecified');
});

test('nested tool uncertainty without a second run header cannot be hidden by direct success facts', async () => {
  const facts = { schema: 'hsm.executor_execution_evidence.v2', outcome: { status: 'succeeded' }, cleanup: 'confirmed', phase: 'finished' };
  const uncertain = [{ tool: 'charge', source: 'provider', success: false, outcome: { status: 'unknown' }, cleanup: 'unconfirmed' }];
  for (const response of [
    { executionEvidence: facts, structuredContent: { toolResults: uncertain } },
    { executionEvidence: facts, result: { toolResults: uncertain } },
    { executionEvidence: facts, result: { structuredContent: { toolResults: uncertain } } },
    { toolResults: uncertain, structuredContent: { executionEvidence: facts } },
  ]) {
    const store = new ExecutionEvidenceStore();
    const scope = store.begin('nested-tool-only');
    const body = { executionId: 'nested-tool-only', evidenceToken: scope.token, tool: 'remote', params: {} };
    await recordToolCallWithEvidence(body, async () => response, store);
    await assert.rejects(recordToolCallWithEvidence(body, async () => { assert.fail('unsafe follow-up dispatch'); }, store), /reconciliation required/);
    assert.equal(store.finish(body.executionId, scope.token).toolResults[0]?.outcome.status, 'unknown');
  }
});

test('flattened remote tool receipts retain unresolved child cleanup separately from returned local cleanup', async () => {
  for (const cleanup of ['unconfirmed', 'unspecified'] as const) {
    const response = { executionEvidence: { schema: 'hsm.executor_execution_evidence.v2', outcome: { status: 'succeeded' }, cleanup: 'confirmed', phase: 'finished' },
      structuredContent: { toolResults: [{ tool: 'charge', source: 'provider', success: true, outcome: { status: 'succeeded' }, cleanup }] } };
    const store = new ExecutionEvidenceStore();
    const scope = store.begin('flatten-cleanup');
    const result = await recordToolCallWithEvidence({ executionId: 'flatten-cleanup', evidenceToken: scope.token, tool: 'remote', params: {} }, async () => response, store);
    assert.equal(result, response, 'the original remote response remains intact');
    assert.equal(response.executionEvidence.cleanup, 'confirmed', 'local cleanup is not relabelled');
    const receipt = store.finish('flatten-cleanup', scope.token).toolResults[0];
    assert.equal(receipt?.outcome.status, 'unknown');
    assert.equal(receipt?.cleanup, cleanup, 'flattening must preserve unresolved child cleanup');
  }
});

test('uncertainty capacity is reserved before dispatch for active and unresolved executions', async () => {
  const store = new ExecutionEvidenceStore({ maxCompleted: 1 });
  const active = store.begin('already-active');
  let calls = 0;
  const attempt = () => runExecutionWithEvidence({ executionId: 'over-capacity', code: '' }, async request => {
    calls += 1;
    return { executionId: request.executionId!, status: 'success' };
  }, store);
  await assert.rejects(attempt(), /evidence capacity/);
  store.interrupt('already-active', active.token);
  await assert.rejects(attempt(), /evidence capacity/);
  assert.equal(calls, 0, 'no callback may dispatch without reserved uncertainty capacity');
  assert.equal(store.get('already-active')?.outcome.status, 'unknown');
});

test('waiting requires trusted cleanup finality before publishing or granting a resume capability', async () => {
  for (const cleanup of [undefined, 'confirmed', 'not_required'] as const) {
    const store = new ExecutionEvidenceStore();
    const request = { executionId: 'waiting-cleanup', code: '' };
    const waiting = await runExecutionWithEvidence(request, async (scoped, _token, _signal, _sandbox, recordCleanup) => {
      if (cleanup) recordCleanup(cleanup);
      return { executionId: scoped.executionId!, status: 'waiting_for_interaction', interaction: { executionId: scoped.executionId!, mode: 'confirm', message: 'continue?' } };
    }, store);
    assert.equal(waiting.status, cleanup ? 'waiting_for_interaction' : 'error');
    if (!cleanup) {
      assert.equal(waiting.executionEvidence?.phase, 'finished');
      await assert.rejects(runExecutionWithEvidence(request, async () => { assert.fail('resume must not dispatch'); }, store), /reconciliation required/);
    } else {
      const resumed = await runExecutionWithEvidence(request, async (scoped, _token, _signal, _sandbox, recordCleanup) => {
        recordCleanup('not_required');
        return { executionId: scoped.executionId!, status: 'success' };
      }, store);
      assert.equal(resumed.status, 'success');
    }
  }
});

test('contradictory backend failure seals the store before direct HTTP can admit resume', async () => {
  for (const status of ['waiting_for_interaction', 'success'] as const) {
    for (const contradiction of [{ error: 'provider refused' }, { isError: true }, { ok: false }]) {
      const store = new ExecutionEvidenceStore();
      const request = { executionId: 'contradictory-backend', code: '' };
      const result = await runExecutionWithEvidence(request, async (scoped, _token, _signal, _sandbox, cleanup) => {
        cleanup('confirmed');
        return { executionId: scoped.executionId!, status, ...contradiction };
      }, store);
      assert.equal(result.status, 'error');
      assert.equal(result.executionEvidence?.phase, 'finished');
      assert.equal(result.executionEvidence?.outcome.status, 'unknown');
      assert.equal(store.get(request.executionId)?.phase, 'finished');
      if ('error' in contradiction) assert.equal(result.error, 'provider refused');
      await assert.rejects(runExecutionWithEvidence(request, async () => { assert.fail('contradictory result must not grant resume'); }, store), /reconciliation required/);
    }
  }
});
