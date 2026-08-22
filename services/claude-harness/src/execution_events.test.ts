import assert from 'node:assert/strict';
import test from 'node:test';

import {
  mirrorExecutionEvent,
  resetExecutionEventBridgeForTests,
  toRuntimeEventV2,
} from './execution_events.js';
import type { CompletionEvent, HostModelBinding } from './types.js';

const COMPANY_ID = '11111111-1111-4111-8111-111111111111';
const RUN_ID = '22222222-2222-4222-8222-222222222222';

const BINDING: HostModelBinding = {
  schema: 'hsm.company_os.host_model_binding.v1',
  provider: 'claude',
  model: 'claude-opus-5',
  effective_model: 'claude-opus-5',
  source: 'claude_host',
  attestation: { authority: 'claude', reference: 'sha256:host' },
  fallback_policy: 'deny',
};

function event(overrides: Partial<CompletionEvent> = {}): CompletionEvent {
  return {
    event_type: 'waiting_approval',
    success: true,
    message: 'secret=do-not-copy-this-message',
    ts_ms: 123,
    task_key: 'task-key',
    task_id: '33333333-3333-4333-8333-333333333333',
    company_id: COMPANY_ID,
    run_id: RUN_ID,
    tool_name: 'execute',
    call_id: '44444444-4444-4444-8444-444444444444',
    input: { token: 'raw-secret', command: 'private command' },
    interaction_kind: 'approval',
    interaction: { password: 'raw-secret', scope: 'workspace' },
    resume_token: 'resume-secret',
    harness_state: 'waiting_approval',
    host_model_binding: BINDING,
    provider: 'claude',
    model: 'claude-opus-5',
    effective_model: 'claude-opus-5',
    usage: { prompt_tokens: 4, completion_tokens: 6, total_tokens: 10 },
    cost_usd: 0.02,
    ...overrides,
  };
}

test('runtime v2 bridge preserves authority, accounting, action metadata, and lineage without raw content', () => {
  resetExecutionEventBridgeForTests();
  const first = toRuntimeEventV2('task-key', { companyId: COMPANY_ID, runId: RUN_ID }, event());
  const second = toRuntimeEventV2(
    'task-key',
    { companyId: COMPANY_ID, runId: RUN_ID },
    event({ event_type: 'tool_complete', interaction_kind: undefined, interaction: undefined }),
  );

  assert.equal(first.schema, 'hsm.company_os.runtime_event.v2');
  assert.equal(first.sequence, 0);
  assert.equal(second.sequence, 1);
  assert.equal(second.parent_event_id, first.event_id);
  assert.deepEqual(first.host_model_binding, BINDING);
  assert.equal(first.provider, 'claude');
  assert.equal(first.model, 'claude-opus-5');
  assert.deepEqual(first.usage, { prompt_tokens: 4, completion_tokens: 6, total_tokens: 10 });
  assert.equal(first.cost_usd, 0.02);
  const action = first.requires_action as { kind?: string; resume_token_digest?: string };
  assert.equal(action.kind, 'approval');
  assert.equal(action.resume_token_digest !== undefined, true);

  const encoded = JSON.stringify(first);
  assert.equal(encoded.includes('do-not-copy-this-message'), false);
  assert.equal(encoded.includes('raw-secret'), false);
  assert.equal(encoded.includes('resume-secret'), false);
});

test('runtime v2 bridge maps rich control fields through bounded projections', () => {
  resetExecutionEventBridgeForTests();
  const rich = toRuntimeEventV2(
    'task-key',
    { companyId: COMPANY_ID, runId: RUN_ID },
    event({
      retry: { attempt: 2, provider_detail: 'raw-rich-secret' },
      compaction: { compacted: true, transcript: 'raw-rich-secret' },
      hooks: { name: 'post_tool', output: 'raw-rich-secret' },
      task_progress: {
        schema: 'hsm.company_os.task_progress.v1',
        task_id: '33333333-3333-4333-8333-333333333333',
        run_id: RUN_ID,
        parent_run_id: null,
        status: 'running',
        completed_steps: 1,
        total_steps: 3,
        output_refs: ['receipt:1'],
        stop_state: null,
        dependency_notifications: ['raw-rich-secret'],
      },
      context: {
        schema: 'hsm.company_os.context_inspection.v1',
        run_id: RUN_ID,
        system_prompt: { text: 'raw-rich-secret' },
        tools: { count: 2 },
        deferred_tools: { count: 1 },
        memory: { digest: 'sha256:memory' },
        messages: { count: 4 },
        attachments: { count: 0 },
        model_window: 100000,
        reserved_output_budget: 2000,
        compaction: { state: 'none' },
      },
      permission: {
        schema: 'hsm.company_os.permission_provenance.v1',
        scope: 'workspace:read',
        source: 'policy:default',
        reason: 'raw-rich-secret',
        expires_at_ms: 999,
        input_digest: 'sha256:input',
        classification: 'temporary',
      },
      mcp: {
        schema: 'hsm.company_os.mcp_lifecycle.v1',
        connector_id: 'github',
        status: 'connected',
        capabilities: ['resources'],
        enabled: true,
        reconnect_allowed: true,
        oauth_state: 'ready',
        resource_count: 2,
        prompt_count: 1,
        elicitation_pending: false,
      },
    }),
  );

  assert.equal((rich.retry as { digest?: string }).digest !== undefined, true);
  assert.equal((rich.compaction as { digest?: string }).digest !== undefined, true);
  assert.equal((rich.hooks as { digest?: string }).digest !== undefined, true);
  assert.equal((rich.context as { schema?: string }).schema, 'hsm.company_os.context_inspection.v1');
  assert.equal((rich.permission as { reason?: string }).reason?.startsWith('sha256:'), true);
  assert.equal((rich.mcp as { connector_id?: string }).connector_id, 'github');
  assert.equal((rich.task_progress as { completed_steps?: number }).completed_steps, 1);
  assert.equal(JSON.stringify(rich).includes('raw-rich-secret'), false);
});

test('bound events post to the v2 run route with authentication and no legacy downgrade', async () => {
  const previousUrl = process.env['HSM_COMPANY_OS_URL'];
  const previousBearer = process.env['HSM_COMPANY_API_BEARER_TOKEN'];
  const previousFetch = globalThis.fetch;
  const calls: Array<{ url: string; init?: RequestInit }> = [];
  try {
    resetExecutionEventBridgeForTests();
    process.env['HSM_COMPANY_OS_URL'] = 'http://company.test/';
    process.env['HSM_COMPANY_API_BEARER_TOKEN'] = 'company-bearer-secret';
    globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
      calls.push({ url: String(input), init });
      return new Response('{}', { status: 201 });
    }) as typeof fetch;

    await mirrorExecutionEvent('task-key', event());

    assert.equal(calls.length, 1);
    assert.match(calls[0].url, /\/agent-runs\/22222222-2222-4222-8222-222222222222\/execution-events\/v2$/);
    assert.equal(calls[0].init?.method, 'POST');
    const headers = new Headers(calls[0].init?.headers);
    assert.equal(headers.get('authorization'), 'Bearer company-bearer-secret');
    const body = JSON.parse(String(calls[0].init?.body)) as Record<string, unknown>;
    assert.equal(body.schema, 'hsm.company_os.runtime_event.v2');
    assert.equal(body.host_model_binding !== undefined, true);
    assert.equal(JSON.stringify(body).includes('company-bearer-secret'), false);
    assert.equal(JSON.stringify(body).includes('raw-secret'), false);
  } finally {
    resetExecutionEventBridgeForTests();
    globalThis.fetch = previousFetch;
    if (previousUrl === undefined) delete process.env['HSM_COMPANY_OS_URL'];
    else process.env['HSM_COMPANY_OS_URL'] = previousUrl;
    if (previousBearer === undefined) delete process.env['HSM_COMPANY_API_BEARER_TOKEN'];
    else process.env['HSM_COMPANY_API_BEARER_TOKEN'] = previousBearer;
  }
});
