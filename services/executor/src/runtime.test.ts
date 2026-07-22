import assert from 'node:assert/strict';
import test from 'node:test';
import { createTools } from './runtime.js';

test('runtime mirror sends evidence capability on call and done', async () => {
  const requests: Array<{ url: string; body: unknown }> = [];
  const originalFetch = globalThis.fetch;
  const originalExit = process.exit;
  globalThis.fetch = (async (input, init) => {
    requests.push({
      url: String(input),
      body: init?.body ? JSON.parse(String(init.body)) : undefined,
    });
    return new Response(JSON.stringify({ ok: true }), {
      status: 200,
      headers: { 'Content-Type': 'application/json' },
    });
  }) as typeof fetch;
  process.exit = ((code?: number) => {
    throw new Error(`exit:${code}`);
  }) as typeof process.exit;

  try {
    const tools = createTools({
      executorBaseUrl: 'http://executor.invalid',
      executionId: 'exec-runtime',
      evidenceToken: 'runtime-token',
    });
    await tools.search('company');
    await tools.describe.tool('company_list_tasks');
    await tools.executor.sources.list();
    await tools.call('company_list_tasks', {});
    await assert.rejects(tools.done('Verified summary'), /exit:0/);
  } finally {
    globalThis.fetch = originalFetch;
    process.exit = originalExit;
  }

  assert.deepEqual(requests, [
    {
      url: 'http://executor.invalid/tools/search?q=company&executionId=exec-runtime&evidenceToken=runtime-token',
      body: undefined,
    },
    {
      url: 'http://executor.invalid/tools/describe/company_list_tasks?executionId=exec-runtime&evidenceToken=runtime-token',
      body: undefined,
    },
    {
      url: 'http://executor.invalid/sources?executionId=exec-runtime&evidenceToken=runtime-token',
      body: undefined,
    },
    {
      url: 'http://executor.invalid/tools/call',
      body: {
        tool: 'company_list_tasks',
        params: {},
        executionId: 'exec-runtime',
        evidenceToken: 'runtime-token',
      },
    },
    {
      url: 'http://executor.invalid/tools/done',
      body: {
        executionId: 'exec-runtime',
        evidenceToken: 'runtime-token',
        summary: 'Verified summary',
      },
    },
  ]);
});
