import assert from 'node:assert/strict';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';

import { ExecutionEvidenceStore } from './execution-evidence.js';
import { KernelJudgeClient, PinnedKernelJudgeAdapter } from './kernel-judge.js';
import { PersistentPythonSessionRegistry, PythonSessionError } from './python-sessions.js';
import type { KernelSandboxRequest } from './kernel-sandbox.js';

const testSandbox = {
  kernelSandboxResolver: (request: KernelSandboxRequest) => ({
    command: request.nodeBin,
    args: request.workerArgs,
    attestation: { mechanism: 'seatbelt' as const, profile: 'python' as const, enforced: true },
  }),
};

test('persistent Python sessions retain state and expose bounded inspection', async () => {
  const workspace = await mkdtemp(join(tmpdir(), 'hsm-python-session-'));
  const sessions = new PersistentPythonSessionRegistry({
    maxOutputBytes: 64,
    idleMs: 60_000,
    ...testSandbox,
  });
  try {
    const created = await sessions.create(workspace);
    assert.equal(created.sandbox.enforced, true);
    assert.equal(created.outputLimitBytes, 64);

    const first = await sessions.execute(created.sessionId, 'counter = 40\nprint("ready")');
    assert.equal(first.ok, true);
    assert.equal(first.output, 'ready\n');

    const second = await sessions.execute(created.sessionId, 'counter += 2\ncounter');
    assert.equal(second.ok, true);
    assert.equal(second.output, '42\n');

    const inspected = sessions.inspect(created.sessionId);
    assert.equal(inspected.executionCount, 2);
    assert.equal(inspected.closed, false);
    assert.deepEqual(inspected.sandbox, created.sandbox);

    const bounded = await sessions.execute(created.sessionId, 'print("x" * 1000)');
    assert.equal(bounded.ok, true);
    assert.equal(bounded.truncated, true);
    assert.ok(Buffer.byteLength(bounded.output, 'utf8') <= 64);

    assert.equal(await sessions.close(created.sessionId), true);
    assert.throws(() => sessions.inspect(created.sessionId), /unknown Python session/);
  } finally {
    await sessions.closeAll();
    await rm(workspace, { recursive: true, force: true });
  }
});

test('persistent Python cells are serialized within one interpreter', async () => {
  const workspace = await mkdtemp(join(tmpdir(), 'hsm-python-serial-'));
  const sessions = new PersistentPythonSessionRegistry({ idleMs: 60_000, ...testSandbox });
  try {
    const { sessionId } = await sessions.create(workspace);
    await sessions.execute(sessionId, 'order = []');
    const slow = sessions.execute(
      sessionId,
      'import time\ntime.sleep(0.05)\norder.append("first")',
    );
    const fast = sessions.execute(sessionId, 'order.append("second")\norder');
    const [, result] = await Promise.all([slow, fast]);
    assert.equal(result.output, "['first', 'second']\n");
  } finally {
    await sessions.closeAll();
    await rm(workspace, { recursive: true, force: true });
  }
});

test('an unexpected Python host stop emits a typed judge receipt and remains unconfirmed', async () => {
  const workspace = await mkdtemp(join(tmpdir(), 'hsm-python-stop-'));
  const evidence = new ExecutionEvidenceStore();
  const sessions = new PersistentPythonSessionRegistry({
    idleMs: 60_000,
    evidenceStore: evidence,
    judge: new KernelJudgeClient([new PinnedKernelJudgeAdapter()]),
    ...testSandbox,
  });
  try {
    const { sessionId } = await sessions.create(workspace);
    await assert.rejects(
      () => sessions.execute(sessionId, 'import os\nos._exit(17)'),
      (error: unknown) => {
        assert.ok(error instanceof PythonSessionError);
        assert.equal(error.stop?.judge.choice, 'unexpected_stop');
        assert.equal(error.stop?.judge.provider, 'pinned');
        assert.equal(error.stop?.recoveryRoute, 'reconciliation_required');
        assert.match(error.executionId ?? '', /^python:/);
        assert.deepEqual(error.executionEvidence?.outcome, { status: 'unknown' });
        assert.equal(error.executionEvidence?.cleanup, 'unconfirmed');
        const retained = error.executionId ? evidence.get(error.executionId) : undefined;
        assert.equal(retained?.judgeReceipts?.[0]?.choice, 'unexpected_stop');
        assert.deepEqual(retained?.outcome, { status: 'unknown' });
        return true;
      },
    );
  } finally {
    await sessions.closeAll();
    await rm(workspace, { recursive: true, force: true });
  }
});
