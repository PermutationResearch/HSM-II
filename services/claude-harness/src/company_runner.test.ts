import assert from 'node:assert/strict';
import test from 'node:test';

import { runCompanyTask } from './company_runner.js';
import type { HostModelBinding, RunRequest } from './types.js';

const COMPANY_ID = '11111111-1111-4111-8111-111111111111';
const TASK_ID = '22222222-2222-4222-8222-222222222222';
const RUN_ID = '33333333-3333-4333-8333-333333333333';
const OTHER_RUN_ID = '44444444-4444-4444-8444-444444444444';

const BINDING: HostModelBinding = {
  schema: 'hsm.company_os.host_model_binding.v1',
  effective_model: 'claude-opus-5',
  model: 'claude-opus-5',
  provider: 'claude',
  source: 'claude_host',
  attestation: { authority: 'claude', reference: 'sha256:test' },
  fallback_policy: 'deny',
};

function response(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  });
}

test('company runner forwards ordered durable events for only the admitted run', async () => {
  const originalFetch = globalThis.fetch;
  const envKeys = [
    'HSM_CONSOLE_URL',
    'HSM_COMPANY_API_BEARER_TOKEN',
    'HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN',
    'HSM_HARNESS_POLL_MS',
  ] as const;
  const previousEnv = Object.fromEntries(envKeys.map((key) => [key, process.env[key]]));
  const requests: Array<{ url: string; init?: RequestInit }> = [];
  const rows = [
    { seq: 1, event_type: 'tool_start', payload: { run_id: OTHER_RUN_ID, tool_name: 'old' } },
    { seq: 2, event_type: 'tool_start', payload: { run_id: RUN_ID, tool_name: 'read_file' } },
    {
      seq: 3,
      event_type: 'execution_settlement_pending',
      created_at: '2026-10-05T12:00:00.000Z',
      payload: { run_id: RUN_ID, status: 'settlement_pending', summary: 'Awaiting bead settlement' },
    },
  ];

  process.env['HSM_CONSOLE_URL'] = 'http://company.test';
  process.env['HSM_COMPANY_API_BEARER_TOKEN'] = 'test-bearer';
  process.env['HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN'] = 'test-principal';
  process.env['HSM_HARNESS_POLL_MS'] = '100';
  globalThis.fetch = (async (input: string | URL | Request, init?: RequestInit) => {
    const url = String(input);
    requests.push({ url, init });
    if (url.endsWith('/execute-worker')) return response({ run_id: RUN_ID });
    if (url.includes('/events?')) return response({ events: rows, last_seq: 3 });
    throw new Error(`unexpected request: ${url}`);
  }) as typeof fetch;

  try {
    const request: RunRequest = {
      task_id: TASK_ID,
      company_id: COMPANY_ID,
      prompt: 'Run the task',
      host_model_binding: BINDING,
    };
    const events = [];
    for await (const event of runCompanyTask(request)) events.push(event);

    assert.deepEqual(events.map((event) => event.event_type), [
      'tool_start',
      'execution_settlement_pending',
    ]);
    assert.deepEqual(events.map((event) => event.sequence), [2, 3]);
    assert.equal(events[0]?.tool_name, 'read_file');
    assert.equal(events[0]?.source, 'company_os');
    assert.equal(events[1]?.harness_state, 'paused');
    assert.equal(events[1]?.success, true);
    assert.equal(events[1]?.message, 'Awaiting bead settlement');
    assert.equal(events[1]?.ts_ms, Date.parse('2026-10-05T12:00:00.000Z'));
    assert.equal(requests.length, 2, 'one admission and one durable event page; no status polling');
    assert.ok(requests[1]?.url.includes('after_seq=0'));
    const executeHeaders = new Headers(requests[0]?.init?.headers);
    assert.equal(executeHeaders.get('authorization'), 'Bearer test-bearer');
    assert.equal(executeHeaders.get('x-hsm-principal-token'), 'test-principal');
    const headers = new Headers(requests[1]?.init?.headers);
    assert.equal(headers.get('authorization'), 'Bearer test-bearer');
    assert.equal(headers.get('x-hsm-principal-token'), 'test-principal');
  } finally {
    globalThis.fetch = originalFetch;
    for (const key of envKeys) {
      const value = previousEnv[key];
      if (value === undefined) delete process.env[key];
      else process.env[key] = value;
    }
  }
});
