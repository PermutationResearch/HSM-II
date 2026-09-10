import assert from 'node:assert/strict';
import test from 'node:test';
import {
  COMPANY_OS_EXECUTOR_REQUEST_SCHEMA,
  handleCompanyOsMcpRequest,
  parseCompanyOsExecutorIdentity,
} from './mcp-http.js';
import { ExecutionEvidenceStore } from './execution-evidence.js';

const executionId = '11111111-1111-4111-8111-111111111111';
const companyId = '22222222-2222-4222-8222-222222222222';

function headers(overrides: Record<string, string> = {}) {
  return {
    'x-hsm-executor-request-schema': COMPANY_OS_EXECUTOR_REQUEST_SCHEMA,
    'x-hsm-execution-id': executionId,
    'x-hsm-company-id': companyId,
    'x-hsm-principal': 'operator',
    'x-hsm-provider-key': 'stripe',
    'x-hsm-tool-key': 'stripe_post_refund',
    'x-hsm-effect-class': 'external_mutation',
    'x-hsm-input-digest': 'sha256:input',
    ...overrides,
  };
}

function request(overrides: Record<string, unknown> = {}) {
  return {
    jsonrpc: '2.0',
    id: executionId,
    method: 'tools/call',
    params: { name: 'stripe_post_refund', arguments: { invoice: 'inv-1' } },
    ...overrides,
  };
}

test('tools/list is a JSON-RPC discovery response and needs no model selection', async () => {
  const response = await handleCompanyOsMcpRequest(
    { jsonrpc: '2.0', id: 'list-1', method: 'tools/list', params: {} },
    undefined,
    {
      listTools: async () => [{ name: 'stripe_post_refund', source: 'stripe', description: 'refund' }],
      callTool: async () => ({ ok: true }),
    },
    new ExecutionEvidenceStore(),
  );

  assert.deepEqual(response, {
    jsonrpc: '2.0',
    id: 'list-1',
    result: { tools: [{ name: 'stripe_post_refund', source: 'stripe', description: 'refund' }] },
  });
});

test('tool calls require the Company OS identity and reject model-bound requests', async () => {
  const dispatch = {
    listTools: async () => [],
    callTool: async () => ({ ok: true }),
  };
  const missingIdentity = await handleCompanyOsMcpRequest(
    request(),
    undefined,
    dispatch,
    new ExecutionEvidenceStore(),
  );
  assert.equal(missingIdentity.error?.code, -32001);

  const modelBound = await handleCompanyOsMcpRequest(
    { ...request(), model: 'some-model' },
    parseCompanyOsExecutorIdentity(headers()),
    dispatch,
    new ExecutionEvidenceStore(),
  );
  assert.equal(modelBound.error?.code, -32602);
  assert.match(modelBound.error?.message ?? '', /model selection/);

  const paramsModelBound = await handleCompanyOsMcpRequest(
    { ...request(), params: { ...request().params, inference_provider: 'some-provider' } },
    parseCompanyOsExecutorIdentity(headers()),
    dispatch,
    new ExecutionEvidenceStore(),
  );
  assert.equal(paramsModelBound.error?.code, -32602);
  assert.match(paramsModelBound.error?.message ?? '', /model selection/);
});

test('a valid call uses the internal evidence scope and returns the provider result', async () => {
  const evidence = new ExecutionEvidenceStore();
  let called: { name: string; params: Record<string, unknown> } | undefined;
  const response = await handleCompanyOsMcpRequest(
    request(),
    parseCompanyOsExecutorIdentity(headers()),
    {
      listTools: async () => [],
      callTool: async (name, params, recordSource) => {
        called = { name, params };
        recordSource('stripe');
        return { content: [{ type: 'text', text: 'ok' }] };
      },
    },
    evidence,
  );

  assert.deepEqual(response, {
    jsonrpc: '2.0',
    id: executionId,
    result: { content: [{ type: 'text', text: 'ok' }] },
  });
  assert.deepEqual(called, {
    name: 'stripe_post_refund',
    params: { invoice: 'inv-1' },
  });
  assert.deepEqual(evidence.get(executionId), {
    schema: 'hsm.executor_execution_evidence.v2', outcome: { status: 'succeeded' }, cleanup: 'unspecified', phase: 'finished',
    toolResults: [{ tool: 'stripe_post_refund', source: 'stripe', success: true, outcome: { status: 'succeeded' }, cleanup: 'unspecified' }],
  });
});

test('provider transport failure returns a typed JSON-RPC error and unknown evidence', async () => {
  const evidence = new ExecutionEvidenceStore();
  const response = await handleCompanyOsMcpRequest(
    request(),
    parseCompanyOsExecutorIdentity(headers()),
    {
      listTools: async () => [],
      callTool: async () => {
        throw new Error('provider secret must not cross the response boundary');
      },
    },
    evidence,
  );

  assert.equal(response.error?.code, -32000);
  assert.equal(response.error?.message, 'Executor MCP tool call failed');
  assert.deepEqual(evidence.get(executionId), {
    schema: 'hsm.executor_execution_evidence.v2', outcome: { status: 'unknown' }, cleanup: 'unspecified', phase: 'finished',
    toolResults: [{ tool: 'stripe_post_refund', source: 'unresolved', success: false, outcome: { status: 'unknown' }, cleanup: 'unspecified' }],
  });
});

test('identity parsing fails closed on a malformed tenant or missing contract header', () => {
  assert.equal(parseCompanyOsExecutorIdentity(headers({ 'x-hsm-company-id': 'other' })), undefined);
  assert.equal(
    parseCompanyOsExecutorIdentity({ ...headers(), 'x-hsm-executor-request-schema': 'v0' }),
    undefined,
  );
});
