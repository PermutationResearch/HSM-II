#!/usr/bin/env node
import { spawnSync } from 'node:child_process';
import assert from 'node:assert/strict';
import { existsSync, mkdtempSync, mkdirSync, realpathSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { release, tmpdir } from 'node:os';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

// Unlike the portable build hook, this gate must never report a platform skip
// as evidence that Linux confinement works.
if (process.platform !== 'linux') {
  process.stderr.write(`Linux sandbox verification requires Linux; received ${process.platform}. No Linux checks ran.\n`);
  process.exit(1);
}

const [major, minor] = process.versions.node.split('.').map(Number);
if (major < 22 || (major === 22 && minor < 13)) {
  process.stderr.write('Linux sandbox verification requires Node 22.13+ with --permission support.\n');
  process.exit(1);
}

const packageRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const env = {
  ...process.env,
  HSM_EXECUTOR_UNSANDBOXED: '0',
  HSM_EXECUTOR_SANDBOX_BACKEND: 'local',
  HSM_EXECUTOR_WORKSPACE_WRITABLE: '0',
  HSM_EXECUTOR_LINUX_SANDBOX_LAUNCHER: resolve(packageRoot, 'dist/hsm-executor-linux-sandbox'),
};

function run(label, args) {
  process.stdout.write(`\n${label}\n`);
  const result = spawnSync(process.execPath, args, {
    cwd: packageRoot,
    env,
    stdio: 'inherit',
  });
  if (result.error || result.status !== 0) {
    process.stderr.write(`${label} failed: ${result.error?.message ?? `exit=${result.status}, signal=${result.signal ?? 'none'}`}\n`);
    process.exit(1);
  }
}

process.stdout.write(`Linux sandbox verification: kernel=${release()} arch=${process.arch} node=${process.versions.node} uid=${process.getuid?.()}\n`);
run('Build locked native Landlock/seccomp launcher', ['scripts/build-linux-sandbox.mjs']);
// Exercise the Rust coding-worker profile directly through the packaged native
// launcher, with no Node permission flags to hide a kernel policy failure.
const fixture = realpathSync(mkdtempSync(resolve(tmpdir(), 'hsm-linux-coding-worker-')));
try {
  const workspace = resolve(fixture, 'workspace');
  const outside = resolve(fixture, 'home-secret');
  mkdirSync(workspace);
  writeFileSync(outside, 'outside-secret');
  const entry = resolve(workspace, 'worker.js');
  writeFileSync(entry, 'verified snapshot');
  const shellBaseline = spawnSync('/bin/sh', ['-c', 'printf baseline-exec-ok'], { encoding: 'utf8' });
  assert.equal(shellBaseline.status, 0, shellBaseline.stderr);
  assert.equal(shellBaseline.stdout, 'baseline-exec-ok');
  const socketBaseline = spawnSync(process.execPath, ['-e', `
    const server = require('node:net').createServer();
    server.listen(0, '127.0.0.1', () => server.close(() => console.log('baseline-socket-ok')));
  `], { encoding: 'utf8', timeout: 10_000 });
  assert.equal(socketBaseline.status, 0, socketBaseline.stderr);
  assert.equal(socketBaseline.stdout.trim(), 'baseline-socket-ok');
  const identity = (path) => statSync(path, { bigint: true });
  const rootIdentity = identity(workspace);
  const node = realpathSync(process.execPath);
  const entryIdentity = identity(node);
  const probe = `
    const assert = require('node:assert/strict');
    const fs = require('node:fs');
    assert.equal(fs.readFileSync(${JSON.stringify(entry)}, 'utf8'), 'verified snapshot');
    fs.writeFileSync('/dev/null', 'discarded');
    const denied = (action) => assert.throws(action, {code: /^(EPERM|EACCES)$/});
    denied(() => fs.writeFileSync(${JSON.stringify(resolve(workspace, 'forbidden'))}, 'x'));
    denied(() => fs.readFileSync(${JSON.stringify(outside)}));
    denied(() => fs.writeFileSync(${JSON.stringify(resolve(fixture, 'outside-write'))}, 'x'));
    const child = require('node:child_process').spawnSync('/bin/sh', ['-c', 'printf escaped']);
    assert.match(child.error?.code ?? '', /^(EPERM|EACCES)$/);
    const socket = require('node:net').connect(9, '127.0.0.1');
    socket.on('connect', () => process.exit(9));
    socket.on('error', (error) => { assert.match(error.code, /^(EPERM|EACCES)$/); console.log('coding-worker-kernel-ok'); });
  `;
  const report = process.report.getReport();
  const runtimeFiles = [...new Set([
    ...report.sharedObjects,
    '/etc/ld.so.cache', '/etc/localtime', '/etc/ssl/openssl.cnf', '/dev/null', '/dev/urandom',
  ].filter(existsSync).map((path) => realpathSync(path)))];
  const args = [
    '--workspace-root', workspace, '--entry-file', node,
    '--workspace-device', String(rootIdentity.dev), '--workspace-inode', String(rootIdentity.ino),
    '--entry-device', String(entryIdentity.dev), '--entry-inode', String(entryIdentity.ino),
    '--profile', 'coding-worker',
    ...runtimeFiles.flatMap((path) => ['--runtime-file', path]),
    '--', node, '-e', probe,
  ];
  const result = spawnSync(env.HSM_EXECUTOR_LINUX_SANDBOX_LAUNCHER, args, { env, encoding: 'utf8', timeout: 10_000 });
  assert.equal(result.error, undefined, result.error?.message);
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stdout.trim(), 'coding-worker-kernel-ok');
  const mismatch = [...args];
  const sourceIdentity = identity(entry);
  for (const [flag, value] of [
    ['--entry-file', entry], ['--entry-device', String(sourceIdentity.dev)], ['--entry-inode', String(sourceIdentity.ino)],
  ]) mismatch[mismatch.indexOf(flag) + 1] = value;
  const refused = spawnSync(env.HSM_EXECUTOR_LINUX_SANDBOX_LAUNCHER, mismatch, { env, encoding: 'utf8', timeout: 10_000 });
  assert.equal(refused.error, undefined, refused.error?.message);
  assert.notEqual(refused.status, 0, 'coding-worker must refuse an admitted entry different from its command');
  assert.equal(refused.stdout, '', 'mismatched executable must never start');
  assert.match(refused.stderr, /coding-worker.*(entry|executable)|command.*entry|entry.*command/i);
  process.stdout.write('Coding-worker snapshot read, write denial, outside read denial, exec denial, and localhost socket denial passed.\n');
} finally {
  rmSync(fixture, { recursive: true, force: true });
}
run('Verify kernel isolation, worker transport, cancellation, cleanup, and evidence', [
  '--import', 'tsx', '--test',
  'src/kernel-sandbox.test.ts',
  'src/sandbox-process.test.ts',
  'src/sandbox.test.ts',
  'src/code-mode-host.test.ts',
  'src/execution-boundary.test.ts',
  'src/execution-evidence.test.ts',
]);
process.stdout.write('\nLinux sandbox verification passed. Review TAP skips: macOS-only probes and architecture/root-specific probes remain separately scoped.\n');
