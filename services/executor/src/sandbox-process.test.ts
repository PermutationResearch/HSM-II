import assert from 'node:assert/strict';
import test from 'node:test';
import { SandboxProcess, prepareSandboxLaunch, sandboxCapabilities } from './sandbox-process.js';
import type { KernelSandboxDecision } from './kernel-sandbox.js';

// These trusted launcher doubles exercise transport/lifecycle behavior. They
// do not claim to test installation of a native confinement policy.
function launcher(source: string): KernelSandboxDecision {
  return {
    command: process.execPath,
    args: ['-e', source],
    attestation: { mechanism: 'landlock-seccomp', profile: 'code-mode', enforced: true },
  };
}
const stdio = ['ignore', 'pipe', 'pipe', 'pipe'] as const;

test('Windows capability refusal precedes launch even with a development opt-out', () => {
  assert.deepEqual(sandboxCapabilities('win32'), {
    platform: 'win32', backend: null, available: false,
    reason: 'Windows containment has not been validated; no production sandbox backend is available',
  });
  assert.throws(() => prepareSandboxLaunch({
    executable: process.execPath, argv: [], workspaceRoot: '.', entryFile: 'missing',
    profile: 'code-mode', platform: 'win32',
  }), /refusing sandbox launch: Windows containment/);
});

test('shared launch refuses an unenforced decision before executing it', () => {
  const decision = launcher('process.exit(0)');
  decision.attestation = { mechanism: 'none', profile: 'code-mode', enforced: false };
  assert.throws(() => new SandboxProcess(decision, { stdio: [...stdio] }), /mandatory kernel enforcement/);
});

test('confirmation remains absent until complete host-pipe readiness and termination awaits close', async () => {
  const host = new SandboxProcess(launcher(`
    require('node:fs').writeSync(3, 'landlock-');
    setTimeout(() => require('node:fs').writeSync(3, 'seccomp\\n'), 30);
    setInterval(() => {}, 1000);
  `), { stdio: [...stdio] });
  try {
    assert.equal(host.sandboxAttestation, undefined);
    assert.equal((await host.ready()).mechanism, 'landlock-seccomp');
    assert.deepEqual(host.sandboxAttestation, { mechanism: 'landlock-seccomp', profile: 'code-mode', enforced: true });
    assert.equal(await host.terminate(), true);
    assert.equal((await host.closed).signal, 'SIGKILL');
    assert.equal(await host.terminate(), true);
  } finally { await host.terminate(); }
});

test('a malformed confirmation rejects readiness and terminates the launch', async () => {
  const host = new SandboxProcess(launcher(`
    require('node:fs').writeSync(3, 'forged\\n');
    setInterval(() => {}, 1000);
  `), { stdio: [...stdio] });
  try {
    await assert.rejects(host.ready(), /attestation was malformed/);
    assert.equal(host.sandboxAttestation, undefined);
    assert.equal(await host.terminate(), true);
    await host.closed;
  } finally { await host.terminate(); }
});

test('a quiet launcher cannot wait forever for enforcement confirmation', async () => {
  const host = new SandboxProcess(launcher('setInterval(() => {}, 1000)'), { stdio: [...stdio] }, 30);
  try {
    await assert.rejects(host.ready(), /confirmation timed out/);
    assert.equal(host.sandboxAttestation, undefined);
    assert.equal(await host.terminate(), true);
  } finally { await host.terminate(); }
});

test('worker stdout cannot substitute for the host-owned confirmation pipe', async () => {
  const host = new SandboxProcess(launcher(`console.log('landlock-seccomp');`), { stdio: [...stdio] });
  try {
    host.child.stdout?.resume();
    await assert.rejects(host.ready(), /ended before attestation|closed before enforcement/);
    assert.equal(host.sandboxAttestation, undefined);
    assert.equal(await host.terminate(), true);
  } finally { await host.terminate(); }
});
