import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, writeFileSync, mkdirSync, realpathSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';

import {
  buildSeatbeltProfile,
  resolveKernelSandbox,
  type KernelSandboxRequest,
} from './kernel-sandbox.js';

const NODE_BIN = realpathSync(process.execPath);

function workspace(): { root: string; entry: string; outside: string } {
  const root = realpathSync(mkdtempSync(join(tmpdir(), 'hsm-kernel-ws-')));
  const entry = join(root, 'worker.js');
  writeFileSync(entry, '// placeholder worker\n');
  // A secret OUTSIDE the workspace the worker must never read.
  const outsideDir = realpathSync(mkdtempSync(join(tmpdir(), 'hsm-kernel-secret-')));
  const outside = join(outsideDir, 'secret.txt');
  writeFileSync(outside, 'TOP SECRET\n');
  return { root, entry, outside };
}

function request(overrides: Partial<KernelSandboxRequest>): KernelSandboxRequest {
  const ws = workspace();
  return {
    nodeBin: NODE_BIN,
    workerArgs: [],
    workspaceRoot: ws.root,
    entryFile: ws.entry,
    profile: 'workspace',
    ...overrides,
  };
}

test('resolveKernelSandbox wraps darwin workers in sandbox-exec with attestation', () => {
  const decision = resolveKernelSandbox(request({ platform: 'darwin', workerArgs: ['x.js'] }));
  assert.equal(decision.command, '/usr/bin/sandbox-exec');
  assert.equal(decision.args[0], '-p');
  assert.equal(decision.args[2], NODE_BIN);
  assert.deepEqual(decision.args.slice(3), ['x.js']);
  assert.deepEqual(decision.attestation, {
    mechanism: 'seatbelt',
    profile: 'workspace',
    enforced: true,
  });
});

test('non-darwin without a launcher fails closed unless opted out', () => {
  assert.throws(
    () => resolveKernelSandbox(request({ platform: 'linux' })),
    /refusing to run an executor worker without a kernel sandbox/,
  );
  const optedOut = resolveKernelSandbox(request({ platform: 'linux', unsandboxedOptOut: true }));
  assert.equal(optedOut.attestation.enforced, false);
  assert.equal(optedOut.attestation.mechanism, 'none');
  assert.equal(optedOut.command, NODE_BIN);
});

// The load-bearing tests: prove the KERNEL profile blocks escape even with NO
// Node --permission flags (a deliberately weakened application layer). These
// run only where Seatbelt exists.
const darwin = process.platform === 'darwin';

test('kernel profile blocks reading outside the workspace with no Node permission flags', { skip: !darwin }, () => {
  const ws = workspace();
  const decision = resolveKernelSandbox({
    nodeBin: NODE_BIN,
    // Deliberately weakened: NO --permission, NO --allow-fs-read. Only the
    // kernel profile stands between this worker and the secret.
    workerArgs: ['-e', `require('node:fs').readFileSync(${JSON.stringify(ws.outside)}, 'utf8')`],
    workspaceRoot: ws.root,
    entryFile: ws.entry,
    profile: 'workspace',
    platform: 'darwin',
  });
  const result = spawnSync(decision.command, decision.args, { encoding: 'utf8' });
  // The launcher itself must have run (no ENOENT), or the denial is vacuous.
  assert.equal(result.error, undefined, `sandbox-exec must be spawnable: ${result.error?.message}`);
  assert.notEqual(result.status, 0, 'reading outside the workspace must fail under the kernel profile');
  assert.doesNotMatch(result.stdout ?? '', /TOP SECRET/, 'secret content must never reach the worker');
  // A genuine Seatbelt denial surfaces as an EPERM/operation-not-permitted,
  // distinguishing it from an unrelated crash.
  assert.match(result.stderr ?? '', /not permitted|EPERM|deny/i, `expected a sandbox denial, got: ${result.stderr}`);
});

test('kernel profile permits reading inside the workspace', { skip: !darwin }, () => {
  const ws = workspace();
  const inside = join(ws.root, 'allowed.txt');
  writeFileSync(inside, 'workspace-visible\n');
  const decision = resolveKernelSandbox({
    nodeBin: NODE_BIN,
    workerArgs: ['-e', `process.stdout.write(require('node:fs').readFileSync(${JSON.stringify(inside)}, 'utf8'))`],
    workspaceRoot: ws.root,
    entryFile: ws.entry,
    profile: 'workspace',
    platform: 'darwin',
  });
  const result = spawnSync(decision.command, decision.args, { encoding: 'utf8' });
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout ?? '', /workspace-visible/);
});

test('read-only profile denies writing into the workspace', { skip: !darwin }, () => {
  const ws = workspace();
  const target = join(ws.root, 'should-not-write.txt');
  const decision = resolveKernelSandbox({
    nodeBin: NODE_BIN,
    workerArgs: ['-e', `require('node:fs').writeFileSync(${JSON.stringify(target)}, 'x')`],
    workspaceRoot: ws.root,
    entryFile: ws.entry,
    profile: 'read-only',
    platform: 'darwin',
  });
  const result = spawnSync(decision.command, decision.args, { encoding: 'utf8' });
  assert.equal(result.error, undefined, `sandbox-exec must be spawnable: ${result.error?.message}`);
  assert.notEqual(result.status, 0, 'read-only profile must deny workspace writes');
  // A genuine Seatbelt write denial, not an unrelated crash (mirrors the
  // read-denial test's assertion for symmetry).
  assert.match(result.stderr ?? '', /not permitted|EPERM|deny/i, `expected a sandbox denial, got: ${result.stderr}`);
  assert.equal(existsSyncFor(target), false, 'the ungoverned file must not exist');
});

function existsSyncFor(path: string): boolean {
  try {
    return realpathSync(path).length > 0;
  } catch {
    return false;
  }
}

test('network is denied under the kernel profile', { skip: !darwin }, () => {
  const ws = workspace();
  const decision = resolveKernelSandbox({
    nodeBin: NODE_BIN,
    workerArgs: [
      '-e',
      `const s=require('node:net').connect(53,'1.1.1.1');s.on('error',()=>process.exit(7));s.on('connect',()=>process.exit(0));setTimeout(()=>process.exit(7),2000);`,
    ],
    workspaceRoot: ws.root,
    entryFile: ws.entry,
    profile: 'workspace',
    platform: 'darwin',
  });
  const result = spawnSync(decision.command, decision.args, { encoding: 'utf8' });
  assert.equal(result.error, undefined, `sandbox-exec must be spawnable: ${result.error?.message}`);
  assert.notEqual(result.status, 0, 'outbound network must be denied');
});

test('localhost TCP egress is permitted while external egress is denied', { skip: !darwin }, async () => {
  // Raw-socket proof that the kernel profile PERMITS loopback TCP. The
  // HTTP-layer proof (fetch under the full worker flag set) is the separate
  // promotion test below; the historical "Node HTTP hangs under sandbox-exec"
  // quirk no longer reproduces now the profile grants the mDNSResponder
  // mach-lookup getaddrinfo needs.
  const { createServer } = await import('node:net');
  const server = createServer((socket) => socket.end());
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  const address = server.address();
  const port = typeof address === 'object' && address ? address.port : 0;
  try {
    const ws = workspace();
    const decision = resolveKernelSandbox({
      nodeBin: NODE_BIN,
      workerArgs: [
        '-e',
        `const s=require('node:net').connect(${port},'127.0.0.1');s.on('connect',()=>process.exit(0));s.on('error',()=>process.exit(9));setTimeout(()=>process.exit(8),3000);`,
      ],
      workspaceRoot: ws.root,
      entryFile: ws.entry,
      profile: 'workspace',
      platform: 'darwin',
    });
    const result = spawnSync(decision.command, decision.args, { encoding: 'utf8' });
    assert.equal(result.error, undefined, `sandbox-exec must be spawnable: ${result.error?.message}`);
    assert.equal(result.status, 0, `localhost TCP egress must be permitted: ${result.stderr}`);
  } finally {
    server.close();
  }
});

test('HTTP over loopback works under the kernel profile with full worker flags', { skip: !darwin }, async () => {
  // Promotion evidence (bead hsm-executor-kernel-sandbox-http-linux-nk0,
  // macOS half): the preamble's real HTTP client (fetch/undici) completes a
  // loopback request under the exact production posture — the kernel profile
  // plus Node's --permission flag set. This retires the historical
  // "HTTP-under-Seatbelt" caveat with a pinned proof instead of a note.
  //
  // MUST use async spawn: spawnSync blocks this process's event loop, so an
  // in-process HTTP server could never send its response — which mimics a
  // sandbox hang and is very likely the origin of the old quirk report (raw
  // net.connect "passed" only because the TCP handshake completes in the
  // kernel's listen backlog without userspace).
  const { createServer } = await import('node:http');
  const server = createServer((_req, res) => res.end('kernel-http-ok'));
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  const address = server.address();
  const port = typeof address === 'object' && address ? address.port : 0;
  try {
    const ws = workspace();
    const probe = join(ws.root, 'fetch-probe.mjs');
    writeFileSync(
      probe,
      `const res = await fetch('http://127.0.0.1:${port}/', { signal: AbortSignal.timeout(5000) });
` +
        `const body = await res.text();
` +
        `if (!res.ok || body !== 'kernel-http-ok') process.exit(9);
`,
    );
    const decision = resolveKernelSandbox({
      nodeBin: NODE_BIN,
      workerArgs: [
        '--permission',
        '--no-addons',
        '--disallow-code-generation-from-strings',
        `--allow-fs-read=${probe}`,
        probe,
      ],
      workspaceRoot: ws.root,
      entryFile: probe,
      profile: 'read-only',
      platform: 'darwin',
    });
    const { spawn } = await import('node:child_process');
    const child = spawn(decision.command, decision.args, { stdio: ['ignore', 'pipe', 'pipe'] });
    let stderr = '';
    child.stderr.on('data', (chunk: Buffer) => { stderr += chunk.toString(); });
    const status = await new Promise<number | null>((resolve) => {
      const timer = setTimeout(() => { child.kill('SIGKILL'); resolve(-1); }, 15_000);
      child.on('exit', (code) => { clearTimeout(timer); resolve(code); });
    });
    assert.equal(status, 0, `loopback HTTP must complete under the kernel profile: ${stderr}`);
  } finally {
    server.close();
  }
});

test('profile string is deny-default and allows only localhost egress', () => {
  const profile = buildSeatbeltProfile(request({ platform: 'darwin' }));
  assert.match(profile, /\(deny default\)/);
  // Localhost is carved out for the executor tool API; nothing broader.
  assert.match(profile, /\(allow network-outbound \(remote ip "localhost:\*"\)\)/);
  assert.doesNotMatch(profile, /remote ip "\*/, 'must not allow arbitrary remote egress');
});

test('code-mode profile grants no network or workspace access', () => {
  const profile = buildSeatbeltProfile(request({ platform: 'darwin', profile: 'code-mode' }));
  assert.match(profile, /\(deny default\)/);
  assert.doesNotMatch(profile, /allow network-outbound/);
  assert.doesNotMatch(profile, /allow mach-lookup/);
  assert.doesNotMatch(profile, /allow file-write/);
});

test('code-mode kernel profile denies localhost TCP egress', { skip: !darwin }, async () => {
  const { createServer } = await import('node:net');
  const server = createServer((socket) => socket.end());
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  const address = server.address();
  const port = typeof address === 'object' && address ? address.port : 0;
  try {
    const ws = workspace();
    const decision = resolveKernelSandbox({
      nodeBin: NODE_BIN,
      workerArgs: [
        '-e',
        `const s=require('node:net').connect(${port},'127.0.0.1');s.on('connect',()=>process.exit(0));s.on('error',()=>process.exit(9));setTimeout(()=>process.exit(8),3000);`,
      ],
      workspaceRoot: ws.root,
      entryFile: ws.entry,
      profile: 'code-mode',
      platform: 'darwin',
    });
    const result = spawnSync(decision.command, decision.args, { encoding: 'utf8' });
    assert.equal(result.error, undefined);
    assert.notEqual(result.status, 0, 'code-mode must not reach localhost directly');
  } finally {
    server.close();
  }
});
