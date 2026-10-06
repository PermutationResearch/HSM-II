import assert from 'node:assert/strict';
import { mkdtemp, rm } from 'node:fs/promises';
import type { AddressInfo } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';

// The router reads its bind address and control bearer at import; this file
// runs in its own process under node --test, so setting them here is local.
const CONTROL = 'c'.repeat(64);
const RUN_TOKEN = 'd'.repeat(64);
process.env['HSM_EXECUTOR_PORT'] = '0';
process.env['HSM_EXECUTOR_HOST'] = '127.0.0.1';
process.env['HSM_EXECUTOR_CONTROL_TOKEN'] = CONTROL;

const { startServer } = await import('./server.js');
const { runCapabilities } = await import('./run-capabilities.js');

const COMPANY = '00000000-0000-0000-0000-00000000000a';
const RUN = '00000000-0000-0000-0000-000000000001';
const TASK = '00000000-0000-0000-0000-000000000002';
const ATTEMPT = '00000000-0000-0000-0000-000000000003';

async function withServer(fn: (base: string, root: string) => Promise<void>): Promise<void> {
  const root = await mkdtemp(join(tmpdir(), 'executor-run-routing-'));
  const server = startServer();
  await new Promise<void>((resolve) => server.once('listening', resolve));
  const { port } = server.address() as AddressInfo;
  try {
    await fn(`http://127.0.0.1:${port}`, root);
  } finally {
    await new Promise<void>((resolve) => server.close(() => resolve()));
    await rm(root, { recursive: true, force: true });
  }
}

async function call(base: string, method: string, path: string, token: string, body?: unknown) {
  const response = await fetch(`${base}${path}`, {
    method,
    headers: { authorization: `Bearer ${token}`, 'content-type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  return { status: response.status, body: (await response.json()) as Record<string, unknown> };
}

test('a run token never reaches host-control routes, including self-approval', async () => {
  await withServer(async (base, root) => {
    runCapabilities.register({ token: RUN_TOKEN, companyId: COMPANY, runId: RUN, taskId: TASK, attemptId: ATTEMPT, workspaceRoot: root });
    try {
      for (const [method, path, body] of [
        ['POST', '/elicit/respond/exec-a', { action: 'accept' }],
        ['GET', '/elicit/pending', undefined],
        ['POST', '/resume', { executionId: 'exec-a', action: 'accept' }],
        ['POST', '/shell/run', { command: 'true' }],
        ['POST', '/python/session', {}],
        ['POST', '/code-mode/session', {}],
        ['POST', '/mcp', {}],
        ['POST', '/runs/register', { token: 'e'.repeat(64), companyId: COMPANY, runId: RUN, taskId: TASK, attemptId: ATTEMPT, workspaceRoot: root }],
        ['POST', '/runs/revoke', { token: RUN_TOKEN }],
        ['POST', '/runs/close', { token: RUN_TOKEN }],
      ] as const) {
        const result = await call(base, method, path, RUN_TOKEN, body);
        assert.equal(result.status, 401, `${method} ${path} must refuse a run token`);
      }
      // The run token is still live afterwards: the refused /runs/revoke did nothing.
      assert(runCapabilities.authorize(`Bearer ${RUN_TOKEN}`));
    } finally {
      runCapabilities.revoke(RUN_TOKEN);
    }
  });
});

test('a run token reaches /execute only in the code-only shape', async () => {
  await withServer(async (base, root) => {
    runCapabilities.register({ token: RUN_TOKEN, companyId: COMPANY, runId: RUN, taskId: TASK, attemptId: ATTEMPT, workspaceRoot: root });
    try {
      const widened = await call(base, 'POST', '/execute', RUN_TOKEN, { code: '1', cwd: '/' });
      assert.equal(widened.status, 400);
      assert.equal(widened.body['code'], 'run_execution_contract');
      const unknown = await call(base, 'POST', '/execute', 'f'.repeat(64), { code: '1' });
      assert.equal(unknown.status, 401);
    } finally {
      runCapabilities.revoke(RUN_TOKEN);
    }
  });
});

test('only the host registers and revokes run tokens', async () => {
  await withServer(async (base, root) => {
    const registered = await call(base, 'POST', '/runs/register', CONTROL, {
      token: RUN_TOKEN, companyId: COMPANY, runId: RUN, taskId: TASK, attemptId: ATTEMPT, workspaceRoot: root, ttlMs: 60_000,
    });
    assert.equal(registered.status, 201);
    const admitted = await call(base, 'POST', '/execute', RUN_TOKEN, { code: '1', timeout: 5 });
    assert.equal(admitted.body['code'], 'run_execution_contract', 'registered token is admitted to /execute');
    const revoked = await call(base, 'POST', '/runs/revoke', CONTROL, { token: RUN_TOKEN });
    assert.equal(revoked.status, 200);
    const afterRevoke = await call(base, 'POST', '/execute', RUN_TOKEN, { code: '1' });
    assert.equal(afterRevoke.status, 401);
  });
});

test('the executor journals run-token executions and only the host can collect them', async () => {
  await withServer(async (base, root) => {
    runCapabilities.register({ token: RUN_TOKEN, companyId: COMPANY, runId: RUN, taskId: TASK, attemptId: ATTEMPT, workspaceRoot: root });
    const executed = await call(base, 'POST', '/execute', RUN_TOKEN, { code: 'return 1' });
    assert.equal(executed.status, 200, JSON.stringify(executed.body));

    const closed = await call(base, 'POST', '/runs/close', CONTROL, { token: RUN_TOKEN });
    assert.equal(closed.status, 200);
    assert.equal(closed.body['schema'], 'hsm.executor_run_evidence.v1');
    assert.equal(closed.body['complete'], true);
    const records = closed.body['records'] as Record<string, unknown>[];
    assert.equal(records.length, 1);
    assert.equal(records[0]!['execution_id'], executed.body['executionId']);
    assert.deepEqual(
      [records[0]!['company_id'], records[0]!['task_id'], records[0]!['run_id'], records[0]!['attempt_id']],
      [COMPANY, TASK, RUN, ATTEMPT],
    );

    // Closing sealed the run: the token no longer executes and cannot be closed twice.
    const afterClose = await call(base, 'POST', '/execute', RUN_TOKEN, { code: 'return 1' });
    assert.equal(afterClose.status, 401);
    const again = await call(base, 'POST', '/runs/close', CONTROL, { token: RUN_TOKEN });
    assert.equal(again.status, 404);
  });
});
