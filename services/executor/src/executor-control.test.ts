import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import {
  executorControlAuthorized,
  routeRequiresExecutorControl,
} from './executor-control.js';
import { shouldRemoveExecutionSourcesAfterResult } from './execution-lifecycle.js';
import { ELICITATION_TTL_MS } from './elicitation.js';
import { DEFAULT_EXECUTION_SOURCE_TTL_MS } from './source-registry.js';

test('executor control routes require a dedicated host-only bearer', () => {
  const env = { HSM_EXECUTOR_CONTROL_TOKEN: 'control-secret' };
  assert.equal(executorControlAuthorized('Bearer control-secret', env), true);
  assert.equal(executorControlAuthorized('Bearer wrong', env), false);
  assert.equal(executorControlAuthorized(undefined, env), false);
  assert.equal(
    executorControlAuthorized('Bearer source-admin-secret', {
      HSM_EXECUTOR_SOURCE_ADMIN_TOKEN: 'source-admin-secret',
    }),
    false,
  );
  assert.equal(
    executorControlAuthorized('Bearer company-api-secret', {
      HSM_COMPANY_API_BEARER_TOKEN: 'company-api-secret',
    }),
    false,
  );
});

test('sandbox-reachable lifecycle routes are host-control authenticated', () => {
  for (const [method, path] of [
    ['POST', '/execute'],
    ['POST', '/runs/register'],
    ['POST', '/runs/revoke'],
    ['POST', '/resume'],
    ['POST', '/shell/run'],
    ['POST', '/shell/session/close'],
    ['POST', '/elicit/respond/exec-a'],
    ['GET', '/elicit/pending'],
    ['POST', '/python/session'],
    ['POST', '/python/session/session-a/execute'],
    ['GET', '/python/session/session-a'],
    ['DELETE', '/python/session/session-a'],
  ] as const) {
    assert.equal(routeRequiresExecutorControl(method, path), true, `${method} ${path}`);
  }

  assert.equal(routeRequiresExecutorControl('GET', '/health'), false);
  assert.equal(routeRequiresExecutorControl('POST', '/elicit/check'), false);
  assert.equal(routeRequiresExecutorControl('POST', '/tools/call'), false);
  assert.equal(routeRequiresExecutorControl('POST', '/mcp'), true);
});

test('ordinary RLM steps retain their scoped source until the lifecycle owner finishes', () => {
  assert.equal(
    shouldRemoveExecutionSourcesAfterResult({
      status: 'success',
      executionId: 'exec-multi-step',
      output: 'continue',
      toolResults: [],
    }),
    false,
  );
  assert.equal(
    shouldRemoveExecutionSourcesAfterResult({
      status: 'error',
      executionId: 'exec-retryable',
      error: 'step failed',
    }),
    false,
  );
  assert.equal(
    shouldRemoveExecutionSourcesAfterResult({
      status: 'waiting_for_interaction',
      executionId: 'exec-waiting',
    }),
    false,
  );
  assert.equal(
    shouldRemoveExecutionSourcesAfterResult({
      status: 'success',
      executionId: 'exec-terminal',
      terminal: { summary: 'done' },
    }),
    true,
  );
});

test('execution source retention outlives the full elicitation response window', () => {
  assert(DEFAULT_EXECUTION_SOURCE_TTL_MS > ELICITATION_TTL_MS);
});

test('Company OS launcher provisions the executor control bearer before child startup', () => {
  const launcher = readFileSync(
    new URL('../../../scripts/company-os-up.sh', import.meta.url),
    'utf8',
  );
  const envExample = readFileSync(
    new URL('../../../.env.example', import.meta.url),
    'utf8',
  );
  assert.match(envExample, /HSM_EXECUTOR_CONTROL_TOKEN/);
  assert.match(launcher, /ensure_executor_control_token/);
  assert.match(launcher, /export HSM_EXECUTOR_CONTROL_TOKEN/);
  const functionStart = launcher.indexOf('ensure_executor_control_token()');
  const functionEnd = launcher.indexOf('\n}\n', functionStart);
  const tokenFunction = launcher.slice(functionStart, functionEnd);
  assert.doesNotMatch(tokenFunction, /HSM_COMPANY_API_BEARER|HSM_COMPANY_API_TOKEN/);
  assert(
    launcher.indexOf('ensure_executor_control_token') < launcher.lastIndexOf('start_executor'),
    'executor control bearer must be prepared before executor and Console child startup',
  );
});

test('executor MCP transport fails closed on non-success HTTP responses', () => {
  const responseModule = readFileSync(new URL('./mcp-response.ts', import.meta.url), 'utf8');
  assert.match(responseModule, /if \(!res\.ok\)/);
  assert.match(responseModule, /executor HTTP \$\{res\.status\}/);
});
