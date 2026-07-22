import assert from 'node:assert/strict';
import test from 'node:test';
import {
  formatExecutorToolResult,
  parseExecutorHttpResponse,
} from './mcp-response.js';

test('executor MCP result formatting preserves success, waiting, and error semantics', () => {
  assert.deepEqual(
    formatExecutorToolResult({
      status: 'success',
      executionId: 'exec-success',
      output: 'complete',
    }),
    { text: 'complete', isError: false },
  );
  assert.deepEqual(
    formatExecutorToolResult({
      status: 'waiting_for_interaction',
      executionId: 'exec-waiting-again',
      interaction: { message: 'still needs input' },
    }),
    {
      text: JSON.stringify({
        status: 'waiting_for_interaction',
        executionId: 'exec-waiting-again',
        interaction: { message: 'still needs input' },
      }),
      isError: false,
    },
  );
  assert.deepEqual(
    formatExecutorToolResult({
      status: 'error',
      executionId: 'exec-error',
      error: 'denied',
    }),
    { text: 'Error: denied', isError: true },
  );
  assert.deepEqual(
    formatExecutorToolResult({ executionId: 'exec-malformed' }),
    { text: 'Error: malformed executor response', isError: true },
  );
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
