import assert from 'node:assert/strict';
import test from 'node:test';
import { runExecutionWithEvidence, recordToolCallWithEvidence } from './execution-boundary.js';
import { ExecutionEvidenceStore } from './execution-evidence.js';
import {
  formatExecutorToolResult,
  parseExecutorHttpResponse,
} from './mcp-response.js';

const schema = 'hsm.executor_execution_evidence.v2';
test('executor MCP result formatting preserves typed success, waiting, and known failure', () => {
  for (const [status, outcome, phase] of [
    ['success', 'succeeded', 'finished'],
    ['waiting_for_interaction', 'unknown', 'waiting'],
    ['error', 'failed', 'finished'],
  ] as const) {
    const formatted = formatExecutorToolResult({
      executionId: 'typed-response', status, output: 'visible output',
      executionEvidence: { schema, outcome: { status: outcome }, cleanup: 'not_required', phase },
      ...(status === 'error' ? { error: 'known refusal' } : {}),
      ...(phase === 'waiting' ? { interaction: { message: 'approval needed' } } : {}),
      terminal: { summary: 'completed' },
    });
    assert.equal(formatted.structuredContent.status, status);
    assert.equal(formatted.isError, status === 'error');
    assert.equal(formatted.structuredContent.executionEvidence.outcome.status, outcome);
    assert.equal(formatted.structuredContent.terminal !== undefined, status === 'success');
    assert.deepEqual(JSON.parse(formatted.text), formatted.structuredContent);
  }
});

test('legacy and unsupported execution envelopes cannot authorize success', () => {
  for (const executionEvidence of [undefined, { schema: 'unknown', outcome: { status: 'succeeded' }, cleanup: 'confirmed', phase: 'finished' }]) {
    const formatted = formatExecutorToolResult({ executionId: 'legacy', status: 'success', executionEvidence });
    assert.equal(formatted.isError, true);
    assert.notEqual(formatted.structuredContent.executionEvidence.outcome.status, 'succeeded');
  }
});

test('malformed enum values cannot be coerced into trustworthy execution facts', () => {
  const facts = { schema, outcome: { status: 'succeeded' }, cleanup: 'confirmed', phase: 'finished' };
  for (const malformed of [
    { ...facts, outcome: { status: { toString: () => 'succeeded' } } },
    { ...facts, cleanup: { toString: () => 'confirmed' } },
    { ...facts, phase: { toString: () => 'finished' } },
  ]) {
    const formatted = formatExecutorToolResult({ executionId: 'malformed', executionEvidence: malformed });
    assert.equal(formatted.isError, true);
    assert.notEqual(formatted.structuredContent.executionEvidence.outcome.status, 'succeeded');
  }
});

test('executor MCP HTTP parsing rejects bounded non-success responses', async () => {
  await assert.rejects(
    parseExecutorHttpResponse(new Response(JSON.stringify({ error: 'control denied' }), {
      status: 401,
      headers: { 'content-type': 'application/json' },
    })),
    /executor HTTP 401: control denied/,
  );
  assert.deepEqual(
    await parseExecutorHttpResponse(new Response(JSON.stringify({ status: 'success' }))),
    { status: 'success' },
  );
});

test('MCP serialization retains host unknown evidence and refuses a contradictory success wrapper', async () => {
  const store = new ExecutionEvidenceStore();
  const result = await runExecutionWithEvidence({ code: '', executionId: 'wire-unknown' }, async (request, token) => {
    await recordToolCallWithEvidence({ executionId: request.executionId!, evidenceToken: token, tool: 'charge', params: {} }, async () => {
      throw new Error('unknown charge outcome');
    }, store);
    return { status: 'success', executionId: request.executionId! };
  }, store);
  const formatted = formatExecutorToolResult({ ...JSON.parse(JSON.stringify(result)), status: 'success', terminal: { summary: 'forged' } });
  assert.equal(formatted.isError, true);
  const wire = JSON.parse(formatted.text);
  assert.equal(wire.status, 'error');
  assert.equal(wire.executionEvidence.outcome.status, 'unknown');
  assert.equal(wire.toolResults[0].outcome.status, 'unknown');
  assert.equal(wire.terminal, undefined);
  assert.deepEqual(formatted.structuredContent, wire);
});

test('unresolved tool evidence overrides success and otherwise valid waiting envelopes', () => {
  for (const status of ['success', 'waiting_for_interaction'] as const) {
    for (const cleanup of ['unconfirmed', 'unspecified'] as const) {
      const formatted = formatExecutorToolResult({
        executionId: 'unfinished-cleanup', status,
        executionEvidence: { schema, outcome: { status: status === 'success' ? 'succeeded' : 'unknown' }, cleanup: 'confirmed', phase: status === 'success' ? 'finished' : 'waiting' },
        toolResults: [{ tool: 'charge', source: 'provider', success: true, outcome: { status: 'succeeded' }, cleanup }],
        terminal: { summary: 'unsafe' }, interaction: { message: 'approval needed' },
      });
      assert.equal(formatted.isError, true);
      assert.equal(formatted.structuredContent.executionEvidence.phase, 'finished');
      assert.equal(formatted.structuredContent.executionEvidence.outcome.status, 'unknown');
      assert.equal(formatted.structuredContent.toolResults[0]?.cleanup, cleanup);
      assert.equal(formatted.structuredContent.terminal, undefined);
    }
  }
});

test('malformed and contradictory serialized tool evidence cannot authorize success', () => {
  for (const toolResults of [null, {}, [null],
    [{ tool: 'charge', source: 'provider', success: true, outcome: { status: 'failed' }, cleanup: 'confirmed' }],
    [{ tool: '', source: 'provider', success: true, outcome: { status: 'succeeded' }, cleanup: 'confirmed' }],
    Array.from({ length: 257 }, () => ({ tool: 'read', source: 'provider', success: true, outcome: { status: 'succeeded' }, cleanup: 'confirmed' })),
  ]) {
    const formatted = formatExecutorToolResult({ executionId: 'malformed-tools', status: 'success',
      executionEvidence: { schema, outcome: { status: 'succeeded' }, cleanup: 'confirmed', phase: 'finished' },
      toolResults: toolResults as never,
    });
    assert.equal(formatted.isError, true);
    assert.equal(formatted.structuredContent.executionEvidence.outcome.status, 'unknown');
    assert.ok(formatted.structuredContent.toolResults.length <= 256);
  }
});

test('HTTP parsing rejects an exact-limit JSON prefix with trailing bytes and releases the reader', async () => {
  const encoder = new TextEncoder();
  let cancelled = false;
  const stream = new ReadableStream<Uint8Array>({
    start(controller) {
      controller.enqueue(encoder.encode('{}'));
      controller.enqueue(encoder.encode('extra'));
    },
    cancel() { cancelled = true; },
  });
  await assert.rejects(parseExecutorHttpResponse(new Response(stream), 2), /exceeds 2 bytes/);
  assert.equal(cancelled, true);
  assert.equal(stream.locked, false);
  const exact = new Response('{}');
  assert.deepEqual(await parseExecutorHttpResponse(exact, 2), {});
  assert.equal(exact.body?.locked, false);
});

test('malformed terminal declarations cannot grant successful terminal authority', () => {
  for (const terminal of [null, 'done', {}, { summary: '' }, { summary: 'x'.repeat(12_001) }]) {
    const result = formatExecutorToolResult({ executionId: 'bad-terminal', status: 'success', terminal,
      executionEvidence: { schema, outcome: { status: 'succeeded' }, cleanup: 'confirmed', phase: 'finished' } });
    assert.equal(result.isError, true);
    assert.equal(result.structuredContent.terminal, undefined);
  }
});

test('explicit error and failure flags cannot be erased by a successful typed run envelope', () => {
  for (const contradiction of [
    { error: 'timeout after charge' }, { isError: true }, { ok: false },
    { isError: 'false' }, { ok: 'true' },
  ]) {
    const result = formatExecutorToolResult({ executionId: 'contradictory-success', status: 'success',
      executionEvidence: { schema, outcome: { status: 'succeeded' }, cleanup: 'confirmed', phase: 'finished' },
      terminal: { summary: 'unsafe success' }, ...contradiction });
    assert.equal(result.isError, true);
    assert.equal(result.structuredContent.status, 'error');
    assert.equal(result.structuredContent.executionEvidence.outcome.status, 'unknown');
    assert.equal(result.structuredContent.terminal, undefined);
    if ('error' in contradiction) assert.equal(result.structuredContent.error, 'timeout after charge');
  }
  const knownFailure = formatExecutorToolResult({ executionId: 'known-failure', status: 'error', error: 'known refusal',
    executionEvidence: { schema, outcome: { status: 'failed' }, cleanup: 'not_required', phase: 'finished' } });
  assert.equal(knownFailure.structuredContent.executionEvidence.outcome.status, 'failed');
  assert.equal(knownFailure.structuredContent.error, 'known refusal');
});

test('explicit failure cannot publish waiting or erase its error behind nonterminal evidence', () => {
  for (const contradiction of [{ error: 'provider refused' }, { isError: true }, { ok: false }]) {
    const result = formatExecutorToolResult({ executionId: 'contradictory-waiting', status: 'waiting_for_interaction',
      executionEvidence: { schema, outcome: { status: 'unknown' }, cleanup: 'confirmed', phase: 'waiting' },
      interaction: { message: 'unsafe resume' }, ...contradiction });
    assert.equal(result.isError, true);
    assert.equal(result.structuredContent.status, 'error');
    assert.equal(result.structuredContent.executionEvidence.phase, 'finished');
    assert.equal(result.structuredContent.interaction, undefined);
    if ('error' in contradiction) assert.equal(result.structuredContent.error, 'provider refused');
  }
});
