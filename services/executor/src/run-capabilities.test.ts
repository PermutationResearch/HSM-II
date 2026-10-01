import assert from 'node:assert/strict';
import { realpathSync } from 'node:fs';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { RunCapabilityRegistry, runScopedExecuteRequest } from './run-capabilities.js';

const COMPANY_A = '00000000-0000-0000-0000-00000000000a';
const COMPANY_B = '00000000-0000-0000-0000-00000000000b';
const RUN = '00000000-0000-0000-0000-000000000001';
const TOKEN_A = 'a'.repeat(64);
const TOKEN_B = 'b'.repeat(64);

test('run credentials bind one company and workspace, expire, and revoke', async () => {
  const rootA = await mkdtemp(join(tmpdir(), 'executor-run-a-'));
  const rootB = await mkdtemp(join(tmpdir(), 'executor-run-b-'));
  let now = 1_000;
  try {
    const registry = new RunCapabilityRegistry(() => now);
    registry.register({
      token: TOKEN_A, companyId: COMPANY_A, runId: RUN, workspaceRoot: rootA, ttlMs: 100,
    });
    registry.register({
      token: TOKEN_B, companyId: COMPANY_B, runId: RUN, workspaceRoot: rootB, ttlMs: 100,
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
    registry.register({ token: TOKEN_A, companyId: COMPANY_A, runId: RUN, workspaceRoot: root });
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
    () => registry.register({ token: TOKEN_A, companyId: COMPANY_A, runId: RUN, workspaceRoot: '/' }),
    /root is invalid/,
  );
  assert.throws(
    () => registry.register({ token: TOKEN_A, companyId: 'other', runId: RUN, workspaceRoot: tmpdir() }),
    /identity is invalid/,
  );
  assert.throws(
    () => registry.register({
      token: TOKEN_A, companyId: COMPANY_A, runId: RUN, workspaceRoot: tmpdir(), ttlMs: 4_000_000,
    }),
    /lifetime is invalid/,
  );
});
