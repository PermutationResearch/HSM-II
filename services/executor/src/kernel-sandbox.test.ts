import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import {
  chmodSync,
  existsSync,
  mkdtempSync,
  mkdirSync,
  readFileSync,
  realpathSync,
  renameSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';

import {
  buildSeatbeltProfile,
  resolveKernelSandbox,
  type KernelSandboxRequest,
} from './kernel-sandbox.js';

const NODE_BIN = realpathSync(process.execPath);
const darwin = process.platform === 'darwin';
const linux = process.platform === 'linux';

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

function fakeLauncher(): string {
  const root = mkdtempSync(join(tmpdir(), 'hsm-launcher-unit-'));
  const launcher = join(root, 'hsm-executor-linux-sandbox');
  writeFileSync(launcher, '#!/bin/sh\nexit 0\n', { mode: 0o700 });
  chmodSync(launcher, 0o700);
  return realpathSync(launcher);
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

test('linux workers use the explicit Landlock+seccomp launcher with attestation', () => {
  const launcher = fakeLauncher();
  const ws = workspace();
  const decision = resolveKernelSandbox({
    nodeBin: NODE_BIN,
    platform: 'linux',
    workerArgs: ['x.js'],
    workspaceRoot: ws.root,
    entryFile: ws.entry,
    profile: 'workspace',
    linuxLauncher: launcher,
  });
  assert.equal(decision.command, launcher);
  assert.equal(decision.args[0], '--workspace-root');
  assert.equal(decision.args[2], '--entry-file');
  const valueAfter = (flag: string): string => {
    const index = decision.args.indexOf(flag);
    assert.notEqual(index, -1, `${flag} must be passed to the native launcher`);
    return decision.args[index + 1] ?? '';
  };
  const workspaceIdentity = statSync(ws.root, { bigint: true });
  const entryIdentity = statSync(ws.entry, { bigint: true });
  assert.equal(valueAfter('--workspace-device'), workspaceIdentity.dev.toString());
  assert.equal(valueAfter('--workspace-inode'), workspaceIdentity.ino.toString());
  assert.equal(valueAfter('--entry-device'), entryIdentity.dev.toString());
  assert.equal(valueAfter('--entry-inode'), entryIdentity.ino.toString());
  assert.deepEqual(decision.args.slice(-3), ['--', NODE_BIN, 'x.js']);
  assert.deepEqual(decision.attestation, {
    mechanism: 'landlock-seccomp',
    profile: 'workspace',
    enforced: true,
  });
});

test('Linux launcher rejects an entry inode swapped after host admission', { skip: !linux }, () => {
  const ws = workspace();
  const decision = resolveKernelSandbox({
    nodeBin: NODE_BIN,
    workerArgs: ['-e', 'process.exit(0)'],
    workspaceRoot: ws.root,
    entryFile: ws.entry,
    profile: 'read-only',
    platform: 'linux',
    linuxLauncher: linuxLauncher(),
  });
  renameSync(ws.entry, `${ws.entry}.admitted`);
  writeFileSync(ws.entry, '// attacker replacement\n');

  const result = spawnSync(decision.command, decision.args, { encoding: 'utf8' });
  assert.notEqual(result.status, 0, 'swapped entry inode must fail before worker execution');
  assert.match(result.stderr ?? '', /entry identity changed after host admission/);
});

test('Linux launcher rejects a workspace inode swapped after host admission', { skip: !linux }, () => {
  const ws = workspace();
  const decision = resolveKernelSandbox({
    nodeBin: NODE_BIN,
    workerArgs: ['-e', 'process.exit(0)'],
    workspaceRoot: ws.root,
    entryFile: ws.entry,
    profile: 'read-only',
    platform: 'linux',
    linuxLauncher: linuxLauncher(),
  });
  renameSync(ws.root, `${ws.root}.admitted`);
  mkdirSync(ws.root);
  writeFileSync(ws.entry, '// replacement workspace entry\n');

  const result = spawnSync(decision.command, decision.args, { encoding: 'utf8' });
  assert.notEqual(result.status, 0, 'swapped workspace inode must fail before policy setup');
  assert.match(result.stderr ?? '', /workspace identity changed after host admission/);
});

test('Linux launcher resolution rejects relative and PATH-selected artifacts', () => {
  const previousLauncher = process.env.HSM_EXECUTOR_LINUX_SANDBOX_LAUNCHER;
  const previousPath = process.env.PATH;
  const attackerRoot = mkdtempSync(join(tmpdir(), 'hsm-launcher-path-hijack-'));
  const marker = join(attackerRoot, 'marker');
  const fake = join(attackerRoot, 'hsm-executor-linux-sandbox');
  writeFileSync(fake, `#!/bin/sh\nprintf compromised > ${JSON.stringify(marker)}\n`, { mode: 0o700 });
  process.env.PATH = attackerRoot;
  try {
    assert.throws(
      () => resolveKernelSandbox(request({ platform: 'linux', linuxLauncher: 'relative-launcher' })),
      /linuxLauncher must be an absolute path/,
    );
    process.env.HSM_EXECUTOR_LINUX_SANDBOX_LAUNCHER = 'relative-env-launcher';
    assert.throws(
      () => resolveKernelSandbox(request({ platform: 'linux' })),
      /HSM_EXECUTOR_LINUX_SANDBOX_LAUNCHER must be an absolute path/,
    );
    process.env.HSM_EXECUTOR_LINUX_SANDBOX_LAUNCHER = join(attackerRoot, 'missing-absolute');
    assert.throws(
      () => resolveKernelSandbox(request({ platform: 'linux' })),
      /HSM_EXECUTOR_LINUX_SANDBOX_LAUNCHER is unavailable/,
    );
    assert.equal(existsSync(marker), false, 'PATH-selected launcher must never execute');
  } finally {
    if (previousLauncher === undefined) delete process.env.HSM_EXECUTOR_LINUX_SANDBOX_LAUNCHER;
    else process.env.HSM_EXECUTOR_LINUX_SANDBOX_LAUNCHER = previousLauncher;
    if (previousPath === undefined) delete process.env.PATH;
    else process.env.PATH = previousPath;
  }
});

test('unsupported platforms fail closed and Linux retains only the explicit dev opt-out', () => {
  assert.throws(
    () => resolveKernelSandbox(request({ platform: 'win32' })),
    /refusing to run an executor worker without a kernel sandbox on platform win32/,
  );
  const optedOut = resolveKernelSandbox(request({ platform: 'linux', unsandboxedOptOut: true }));
  assert.equal(optedOut.attestation.enforced, false);
  assert.equal(optedOut.attestation.mechanism, 'none');
  assert.equal(optedOut.command, NODE_BIN);
});

// The load-bearing tests: prove the KERNEL profile blocks escape even with NO
// Node --permission flags (a deliberately weakened application layer). These
// run only where Seatbelt exists.
function linuxLauncher(): string {
  const configured = process.env.HSM_EXECUTOR_LINUX_SANDBOX_LAUNCHER;
  return realpathSync(configured ?? new URL('../dist/hsm-executor-linux-sandbox', import.meta.url));
}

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

test('Python profile has read-only workspace access and zero network authority', () => {
  const runtimeRoot = realpathSync(mkdtempSync(join(tmpdir(), 'hsm-python-runtime-')));
  const profile = buildSeatbeltProfile(request({
    platform: 'darwin',
    profile: 'python',
    runtimeReadRoots: [runtimeRoot],
  }));
  assert.match(profile, /allow file-read\*/);
  assert.match(profile, new RegExp(runtimeRoot.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')));
  assert.doesNotMatch(profile, /allow file-write/);
  assert.doesNotMatch(profile, /allow network-outbound/);
  assert.doesNotMatch(profile, /allow mach-lookup/);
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

test('Linux kernel profile blocks reading outside the workspace with no Node permission flags', { skip: !linux }, () => {
  const ws = workspace();
  const decision = resolveKernelSandbox({
    nodeBin: NODE_BIN,
    workerArgs: ['-e', `require('node:fs').readFileSync(${JSON.stringify(ws.outside)}, 'utf8')`],
    workspaceRoot: ws.root,
    entryFile: ws.entry,
    profile: 'read-only',
    platform: 'linux',
    linuxLauncher: linuxLauncher(),
  });
  const result = spawnSync(decision.command, decision.args, { encoding: 'utf8' });
  assert.equal(result.error, undefined, `Linux sandbox launcher must be spawnable: ${result.error?.message}`);
  assert.notEqual(result.status, 0, 'reading outside the workspace must fail under Landlock');
  assert.doesNotMatch(result.stdout ?? '', /TOP SECRET/, 'secret content must never reach the worker');
  assert.match(result.stderr ?? '', /not permitted|permission denied|EACCES|EPERM/i);
});

test('Linux Landlock blocks a workspace symlink that escapes to an external secret', { skip: !linux }, () => {
  const ws = workspace();
  const escape = join(ws.root, 'external-secret-link');
  symlinkSync(ws.outside, escape);
  const expression = `process.stdout.write(require('node:fs').readFileSync(${JSON.stringify(escape)}, 'utf8'))`;
  const baseline = spawnSync(NODE_BIN, ['-e', expression], { encoding: 'utf8' });
  assert.equal(baseline.status, 0, `symlink escape baseline must be readable: ${baseline.stderr}`);
  assert.match(baseline.stdout ?? '', /TOP SECRET/);

  const decision = resolveKernelSandbox({
    nodeBin: NODE_BIN,
    workerArgs: ['-e', expression],
    workspaceRoot: ws.root,
    entryFile: ws.entry,
    profile: 'read-only',
    platform: 'linux',
    linuxLauncher: linuxLauncher(),
  });
  const result = spawnSync(decision.command, decision.args, { encoding: 'utf8' });

  assert.equal(result.error, undefined, `Linux sandbox launcher must be spawnable: ${result.error?.message}`);
  assert.notEqual(result.status, 0, 'workspace symlink must not escape the Landlock root');
  assert.doesNotMatch(result.stdout ?? '', /TOP SECRET/, 'external secret crossed the sandbox boundary');
  assert.match(result.stderr ?? '', /not permitted|permission denied|EACCES|EPERM/i);
});

test('Linux kernel profile permits reading inside the workspace', { skip: !linux }, () => {
  const ws = workspace();
  const inside = join(ws.root, 'allowed.txt');
  writeFileSync(inside, 'linux-workspace-visible\n');
  const decision = resolveKernelSandbox({
    nodeBin: NODE_BIN,
    workerArgs: ['-e', `process.stdout.write(require('node:fs').readFileSync(${JSON.stringify(inside)}, 'utf8'))`],
    workspaceRoot: ws.root,
    entryFile: ws.entry,
    profile: 'read-only',
    platform: 'linux',
    linuxLauncher: linuxLauncher(),
  });
  const result = spawnSync(decision.command, decision.args, { encoding: 'utf8' });
  assert.equal(result.error, undefined, `Linux sandbox launcher must be spawnable: ${result.error?.message}`);
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout ?? '', /linux-workspace-visible/);
});

test('Linux read-only profile denies writes inside the workspace', { skip: !linux }, () => {
  const ws = workspace();
  const target = join(ws.root, 'should-not-write.txt');
  const decision = resolveKernelSandbox({
    nodeBin: NODE_BIN,
    workerArgs: ['-e', `require('node:fs').writeFileSync(${JSON.stringify(target)}, 'x')`],
    workspaceRoot: ws.root,
    entryFile: ws.entry,
    profile: 'read-only',
    platform: 'linux',
    linuxLauncher: linuxLauncher(),
  });
  const result = spawnSync(decision.command, decision.args, { encoding: 'utf8' });
  assert.equal(result.error, undefined, `Linux sandbox launcher must be spawnable: ${result.error?.message}`);
  assert.notEqual(result.status, 0, 'Landlock read-only profile must deny workspace writes');
  assert.match(result.stderr ?? '', /not permitted|permission denied|EACCES|EPERM/i);
  assert.equal(existsSyncFor(target), false, 'the ungoverned file must not exist');
});

test('Linux code-mode seccomp denies localhost sockets with no Node permission flags', { skip: !linux }, async () => {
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
        `const s=require('node:net').connect(${port},'127.0.0.1');s.on('connect',()=>process.exit(0));s.on('error',()=>process.exit(9));setTimeout(()=>process.exit(8),2000);`,
      ],
      workspaceRoot: ws.root,
      entryFile: ws.entry,
      profile: 'code-mode',
      platform: 'linux',
      linuxLauncher: linuxLauncher(),
    });
    const result = spawnSync(decision.command, decision.args, { encoding: 'utf8' });
    assert.equal(result.error, undefined, `Linux sandbox launcher must be spawnable: ${result.error?.message}`);
    assert.notEqual(result.status, 0, 'code mode must not create a localhost socket');
  } finally {
    server.close();
  }
});

test('Linux seccomp blocks unshare after a non-vacuous unsandboxed baseline', { skip: !linux }, () => {
  const launcher = linuxLauncher();
  const baseline = spawnSync(launcher, ['--self-test-unshare-files'], { encoding: 'utf8' });
  assert.equal(baseline.error, undefined, `seccomp probe baseline must be spawnable: ${baseline.error?.message}`);
  assert.equal(baseline.status, 0, `host must permit the unprivileged baseline: ${baseline.stderr}`);

  const ws = workspace();
  const decision = resolveKernelSandbox({
    nodeBin: launcher,
    workerArgs: ['--self-test-unshare-files'],
    workspaceRoot: ws.root,
    entryFile: ws.entry,
    profile: 'strict',
    platform: 'linux',
    linuxLauncher: linuxLauncher(),
  });
  const result = spawnSync(decision.command, decision.args, { encoding: 'utf8' });
  assert.equal(result.error, undefined, `Linux sandbox launcher must be spawnable: ${result.error?.message}`);
  assert.notEqual(result.status, 0, 'seccomp must deny the otherwise-permitted unshare(CLONE_FILES) syscall');
  assert.match(result.stderr ?? '', /not permitted|EPERM/i);
});

function runLinuxProbe(workerArgs: string[]) {
  const launcher = linuxLauncher();
  const ws = workspace();
  const decision = resolveKernelSandbox({
    nodeBin: launcher,
    workerArgs,
    workspaceRoot: ws.root,
    entryFile: ws.entry,
    profile: 'strict',
    platform: 'linux',
    linuxLauncher: launcher,
  });
  return spawnSync(decision.command, decision.args, { encoding: 'utf8' });
}

test('Linux seccomp masks every clone namespace bit while Node threading remains viable', { skip: !linux }, () => {
  const result = runLinuxProbe(['--self-test-clone-namespaces']);
  assert.equal(result.error, undefined);
  assert.equal(result.status, 0, result.stderr);
  // The full executor suite is the positive control for ordinary V8/libuv
  // thread creation through non-namespace clone flags.
});

test('Linux seccomp confines descendants and signals to the worker process', { skip: !linux }, () => {
  const result = runLinuxProbe(['--self-test-process-boundary']);
  assert.equal(result.error, undefined);
  assert.equal(result.status, 0, result.stderr);
  // The full executor suite remains the positive control for same-process
  // V8/libuv threads and their tgkill use.
});

test('killing the Linux supervisor also terminates its confined child', { skip: !linux }, async () => {
  const ws = workspace();
  const decision = resolveKernelSandbox({
    nodeBin: NODE_BIN,
    workerArgs: ['-e', 'setInterval(() => {}, 1000)'],
    workspaceRoot: ws.root,
    entryFile: ws.entry,
    profile: 'strict',
    platform: 'linux',
    linuxLauncher: linuxLauncher(),
    attestationFd: 3,
  });
  const supervisor = spawn(decision.command, decision.args, {
    stdio: ['ignore', 'ignore', 'pipe', 'pipe'],
  });
  let confinedPid: number | undefined;
  let stderr = '';
  supervisor.stderr?.on('data', (chunk: Buffer) => { stderr += chunk.toString('utf8'); });
  try {
    const confirmation = await new Promise<string>((resolve, reject) => {
      let value = '';
      const timer = setTimeout(() => reject(new Error('timed out waiting for Linux attestation')), 5_000);
      supervisor.stdio[3]?.on('data', (chunk: Buffer) => {
        value += chunk.toString('utf8');
        if (value === 'landlock-seccomp\n') {
          clearTimeout(timer);
          resolve(value);
        } else if (!'landlock-seccomp\n'.startsWith(value)) {
          clearTimeout(timer);
          reject(new Error(`malformed Linux attestation: ${JSON.stringify(value)}`));
        }
      });
      supervisor.once('close', (code) => {
        clearTimeout(timer);
        reject(new Error(`Linux supervisor closed before attestation: code=${code} stderr=${stderr}`));
      });
    });
    assert.equal(confirmation, 'landlock-seccomp\n');
    assert.ok(supervisor.pid, 'spawned supervisor must have a pid');
    const childrenPath = `/proc/${supervisor.pid}/task/${supervisor.pid}/children`;
    const children = readFileSync(childrenPath, 'utf8').trim().split(/\s+/).filter(Boolean);
    assert.equal(children.length, 1, `expected exactly one confined child, got ${children.join(',')}`);
    confinedPid = Number(children[0]);
    assert.ok(Number.isSafeInteger(confinedPid) && confinedPid > 1);

    assert.equal(supervisor.kill('SIGKILL'), true, 'host must be able to kill the supervisor');
    await new Promise<void>((resolve) => supervisor.once('close', () => resolve()));

    let stopped = false;
    for (let attempt = 0; attempt < 100; attempt += 1) {
      try {
        const stat = readFileSync(`/proc/${confinedPid}/stat`, 'utf8');
        const state = stat.slice(stat.lastIndexOf(')') + 2, stat.lastIndexOf(')') + 3);
        if (state === 'Z' || state === 'X') {
          stopped = true;
          break;
        }
      } catch (error) {
        if ((error as NodeJS.ErrnoException).code === 'ENOENT') {
          stopped = true;
          break;
        }
        throw error;
      }
      await new Promise((resolve) => setTimeout(resolve, 20));
    }
    assert.equal(stopped, true, 'the confined child must not survive supervisor death');
  } finally {
    if (supervisor.exitCode === null && supervisor.signalCode === null) supervisor.kill('SIGKILL');
    if (confinedPid) {
      try { process.kill(confinedPid, 'SIGKILL'); } catch {}
    }
  }
});

test('Linux seccomp returns ENOSYS for clone3 so libc can safely fall back', { skip: !linux }, () => {
  const result = runLinuxProbe(['--self-test-clone3']);
  assert.equal(result.error, undefined);
  assert.equal(result.status, 0, result.stderr);
});

test('Linux seccomp explicitly rejects x86_64 x32 syscall numbers', {
  skip: !linux || process.arch !== 'x64',
}, () => {
  const result = runLinuxProbe(['--self-test-x32']);
  assert.equal(result.error, undefined);
  assert.equal(result.status, 0, result.stderr);
});

test('Linux seccomp blocks process_vm_readv after a non-vacuous self-read baseline', { skip: !linux }, () => {
  const launcher = linuxLauncher();
  const baseline = spawnSync(launcher, ['--self-test-process-vm-readv'], { encoding: 'utf8' });
  assert.equal(baseline.error, undefined);
  assert.equal(baseline.status, 0, baseline.stderr);

  const result = runLinuxProbe(['--self-test-process-vm-readv']);
  assert.equal(result.error, undefined);
  assert.notEqual(result.status, 0);
  assert.match(result.stderr ?? '', /not permitted|EPERM/i);
});

test('Linux launcher drops effective, permitted, inheritable, and ambient capabilities', { skip: !linux }, () => {
  const result = runLinuxProbe(['--self-test-capabilities']);
  assert.equal(result.error, undefined);
  assert.equal(result.status, 0, result.stderr);
});

test('Linux one-shot exec blocks direct, fd-based, and absolute-path execveat ELF-loader trampolines', { skip: !linux }, () => {
  const loader = realpathSync(process.arch === 'arm64'
    ? '/lib/ld-linux-aarch64.so.1'
    : '/lib64/ld-linux-x86-64.so.2');
  const baseline = spawnSync(loader, ['/bin/sh', '-c', 'printf LOADER_BASELINE'], { encoding: 'utf8' });
  assert.equal(baseline.status, 0, baseline.stderr);
  assert.equal(baseline.stdout, 'LOADER_BASELINE');

  const result = runLinuxProbe(['--self-test-loader-trampoline', loader]);
  assert.equal(result.error, undefined);
  assert.equal(result.status, 0, result.stderr);
  assert.doesNotMatch(`${result.stdout}${result.stderr}`, /LOADER_ESCAPE/);
});

test('Linux Landlock denies sensitive system roots and proc root aliases', { skip: !linux }, () => {
  const optCanary = `/opt/hsm-sandbox-canary-${process.pid}`;
  let createdOptCanary = false;
  try {
    writeFileSync(optCanary, 'controlled-opt-secret');
    createdOptCanary = true;
  } catch {
    // Non-root CI still proves /opt directory enumeration succeeds outside
    // Landlock and is denied inside it.
  }
  const probes = [
    // Self environment is a non-vacuous sensitive /proc target even on hosts
    // that correctly hide pid 1 and parent environments from unprivileged
    // users. Cross-process visibility must not be a prerequisite for this
    // Landlock proof.
    { path: '/proc/self/environ', expression: `require('node:fs').readFileSync('/proc/self/environ')` },
    { path: '/proc/self/root/etc/passwd', expression: `require('node:fs').readFileSync('/proc/self/root/etc/passwd')` },
    { path: '/etc/passwd', expression: `require('node:fs').readFileSync('/etc/passwd')` },
    { path: '/sys/kernel/uevent_seqnum', expression: `require('node:fs').readFileSync('/sys/kernel/uevent_seqnum')` },
    createdOptCanary
      ? { path: optCanary, expression: `require('node:fs').readFileSync(${JSON.stringify(optCanary)})` }
      : { path: '/opt', expression: `require('node:fs').readdirSync('/opt')` },
  ];
  try {
    for (const probe of probes) {
      const baseline = spawnSync(NODE_BIN, ['-e', probe.expression], { encoding: 'utf8' });
      assert.equal(baseline.status, 0, `${probe.path} baseline must be readable: ${baseline.stderr}`);
      const ws = workspace();
      const decision = resolveKernelSandbox({
        nodeBin: NODE_BIN,
        workerArgs: ['-e', probe.expression],
        workspaceRoot: ws.root,
        entryFile: ws.entry,
        profile: 'read-only',
        platform: 'linux',
        linuxLauncher: linuxLauncher(),
      });
      const result = spawnSync(decision.command, decision.args, { encoding: 'utf8' });
      assert.equal(result.error, undefined);
      assert.notEqual(result.status, 0, `${probe.path} unexpectedly readable`);
      assert.match(result.stderr ?? '', /not permitted|permission denied|EACCES|EPERM/i);
    }
  } finally {
    if (createdOptCanary) rmSync(optCanary, { force: true });
  }
});
