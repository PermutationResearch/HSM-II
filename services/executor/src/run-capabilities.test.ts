import assert from 'node:assert/strict';
import { realpathSync } from 'node:fs';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { RunCapabilityRegistry, runEvidenceRecord, runScopedExecuteRequest } from './run-capabilities.js';

const COMPANY_A = '00000000-0000-0000-0000-00000000000a';
const COMPANY_B = '00000000-0000-0000-0000-00000000000b';
const RUN = '00000000-0000-0000-0000-000000000001';
const TASK = '00000000-0000-0000-0000-000000000002';
const ATTEMPT = '00000000-0000-0000-0000-000000000003';
const TOKEN_A = 'a'.repeat(64);
const TOKEN_B = 'b'.repeat(64);

test('run credentials bind one company and workspace, expire, and revoke', async () => {
  const rootA = await mkdtemp(join(tmpdir(), 'executor-run-a-'));
  const rootB = await mkdtemp(join(tmpdir(), 'executor-run-b-'));
  let now = 1_000;
  try {
    const registry = new RunCapabilityRegistry(() => now);
    registry.register({
      token: TOKEN_A, companyId: COMPANY_A, runId: RUN, taskId: TASK, attemptId: ATTEMPT, workspaceRoot: rootA, ttlMs: 100,
    });
    registry.register({
      token: TOKEN_B, companyId: COMPANY_B, runId: RUN, taskId: TASK, attemptId: ATTEMPT, workspaceRoot: rootB, ttlMs: 100,
    });
    assert.equal(registry.authorize(`Bearer ${TOKEN_A}`)?.companyId, COMPANY_A);
    assert.equal(registry.authorize(`Bearer ${TOKEN_A}`)?.workspaceRoot, realpathSync(rootA));
    assert.equal(registry.authorize(`Bearer ${TOKEN_B}`)?.workspaceRoot, realpathSync(rootB));
    assert.equal(registry.authorize('Bearer wrong'), undefined);
    registry.revoke(TOKEN_A);
    assert.equal(registry.authorize(`Bearer ${TOKEN_A}`), undefined);
    now += 101;
    assert.equal(registry.authorize(`Bearer ${TOKEN_B}`), undefined);
  } finally {
    await rm(rootA, { recursive: true, force: true });
    await rm(rootB, { recursive: true, force: true });
  }
});

test('run execute grants code only, with host-bound root and fixed budget', async () => {
  const root = await mkdtemp(join(tmpdir(), 'executor-run-root-'));
  try {
    const registry = new RunCapabilityRegistry();
    registry.register({ token: TOKEN_A, companyId: COMPANY_A, runId: RUN, taskId: TASK, attemptId: ATTEMPT, workspaceRoot: root });
    const capability = registry.authorize(`Bearer ${TOKEN_A}`);
    assert(capability);
    assert.deepEqual(runScopedExecuteRequest({ code: 'console.log(1)' }, capability), {
      code: 'console.log(1)',
      cwd: realpathSync(root),
      timeout: 30_000,
      allowInteraction: false,
    });
    for (const field of [
      { cwd: '/Users/someone/.ssh' },
      { timeout: 999_999_999 },
      { env: { SECRET: 'x' } },
      { executionId: 'another-run' },
      { allowInteraction: true },
    ]) {
      assert.throws(
        () => runScopedExecuteRequest({ code: 'console.log(1)', ...field }, capability),
        /code only/,
        JSON.stringify(field),
      );
    }
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

test('registration refuses unbounded roots, invalid identity and lifetime', () => {
  const registry = new RunCapabilityRegistry();
  assert.throws(
    () => registry.register({ token: TOKEN_A, companyId: COMPANY_A, runId: RUN, taskId: TASK, attemptId: ATTEMPT, workspaceRoot: '/' }),
    /root is invalid/,
  );
  assert.throws(
    () => registry.register({ token: TOKEN_A, companyId: 'other', runId: RUN, taskId: TASK, attemptId: ATTEMPT, workspaceRoot: tmpdir() }),
    /identity is invalid/,
  );
  assert.throws(
    () => registry.register({
      token: TOKEN_A, companyId: COMPANY_A, runId: RUN, taskId: TASK, attemptId: ATTEMPT, workspaceRoot: tmpdir(), ttlMs: 4_000_000,
    }),
    /lifetime is invalid/,
  );
  assert.throws(
    () => registry.register({ token: TOKEN_A, companyId: COMPANY_A, runId: RUN, taskId: 'task', attemptId: ATTEMPT, workspaceRoot: tmpdir() }),
    /identity is invalid/,
  );
});

async function registeredCapability(registry: RunCapabilityRegistry, token: string) {
  const root = await mkdtemp(join(tmpdir(), 'executor-run-evidence-'));
  registry.register({
    token, companyId: COMPANY_A, runId: RUN, taskId: TASK, attemptId: ATTEMPT, workspaceRoot: root,
  });
  const capability = registry.authorize(`Bearer ${token}`);
  assert(capability);
  return { capability, root };
}

test('run evidence carries host-registered identity and excludes worker output', async () => {
  const registry = new RunCapabilityRegistry();
  const { capability, root } = await registeredCapability(registry, TOKEN_A);
  try {
    capability.evidence.begin();
    capability.evidence.finish(runEvidenceRecord(capability, {
      status: 'success',
      executionId: 'exec-1',
      output: 'worker-authored output must not enter the evidence journal',
      toolResults: [{ tool: 'read', source: 'native', success: true }],
      terminal: { summary: 'done' },
    }));
    const evidence = registry.close(TOKEN_A);
    assert(evidence);
    assert.equal(evidence.schema, 'hsm.executor_run_evidence.v1');
    assert.equal(evidence.complete, true);
    assert.equal(evidence.records.length, 1);
    const record = evidence.records[0] as Record<string, unknown>;
    assert.equal(record['schema'], 'hsm.vendor_mcp_evidence.v2');
    assert.deepEqual(
      [record['company_id'], record['task_id'], record['run_id'], record['attempt_id']],
      [COMPANY_A, TASK, RUN, ATTEMPT],
    );
    assert.equal(record['mcp_tool'], 'execute');
    // A result without v2 execution evidence cannot claim success.
    assert.equal(record['status'], 'error');
    assert.equal(record['terminal'], null);
    assert.equal(record['output'], undefined);
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

test('closing seals the run token and is single-use', async () => {
  const registry = new RunCapabilityRegistry();
  const { root } = await registeredCapability(registry, TOKEN_A);
  try {
    assert(registry.close(TOKEN_A));
    assert.equal(registry.authorize(`Bearer ${TOKEN_A}`), undefined);
    assert.equal(registry.close(TOKEN_A), undefined);
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

test('run evidence is incomplete when an execution is in flight, abandoned, or dropped', async () => {
  const registry = new RunCapabilityRegistry();
  const tokenC = 'c'.repeat(64);
  const inFlight = await registeredCapability(registry, TOKEN_A);
  const abandoned = await registeredCapability(registry, TOKEN_B);
  const dropped = await registeredCapability(registry, tokenC);
  try {
    inFlight.capability.evidence.begin();
    assert.equal(registry.close(TOKEN_A)?.complete, false, 'still running');

    abandoned.capability.evidence.begin();
    abandoned.capability.evidence.abandon();
    assert.equal(registry.close(TOKEN_B)?.complete, false, 'ended without a result');

    for (let index = 0; index <= 512; index += 1) {
      dropped.capability.evidence.begin();
      dropped.capability.evidence.finish(
        runEvidenceRecord(dropped.capability, { status: 'success', executionId: `exec-${index}` }),
      );
    }
    const evidence = registry.close(tokenC);
    assert.equal(evidence?.complete, false, 'record limit exceeded');
    assert.equal(evidence?.records.length, 512);
  } finally {
    for (const root of [inFlight.root, abandoned.root, dropped.root]) {
      await rm(root, { recursive: true, force: true });
    }
  }
});
