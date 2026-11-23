// The one start command for Research Chat (scripts/research-chat-up.sh, 2026-11-23): a fresh clone gets from the
// command to the page address without reading the desk's code. These tests copy the script into a scratch tree with
// a stand-in desk server, so they never start the real desk or touch its ports.
import assert from 'node:assert/strict';
import test from 'node:test';
import { spawn } from 'node:child_process';
import { chmodSync, copyFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { mkdtemp, rm } from 'node:fs/promises';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';

const SCRIPT = new URL('../../../scripts/research-chat-up.sh', import.meta.url).pathname;
const STAND_IN = `import {createServer} from 'node:http';
const port = Number(process.env.RESEARCH_WORKSPACE_PORT);
createServer((req, res) => res.end('stand-in')).listen(port, '127.0.0.1', function () {
  console.log('stand-in cwd: ' + process.cwd());
  console.log('Research workspace: http://127.0.0.1:' + this.address().port + '/stand-in-token/');
});
process.once('SIGTERM', () => process.exit(0));
`;

async function scratchTree({ installed = true } = {}) {
  const root = await mkdtemp(join(tmpdir(), 'research-chat-up-'));
  const put = (rel, text, mode) => { const f = join(root, rel); mkdirSync(dirname(f), { recursive: true }); writeFileSync(f, text); if (mode) chmodSync(f, mode); };
  mkdirSync(join(root, 'scripts')); copyFileSync(SCRIPT, join(root, 'scripts/research-chat-up.sh'));
  put('web/market-desk/research/local-workspace-server.mjs', STAND_IN);
  put('web/research/core/json-runtime/package-lock.json', '{}\n');
  if (installed) put('web/research/core/json-runtime/node_modules/.package-lock.json', '{}\n');
  // A stand-in npm: records how it was called and leaves what a finished install leaves.
  put('bin/npm', '#!/bin/sh\necho "$PWD $*" >> "$NPM_LOG"\nmkdir -p node_modules && echo "{}" > node_modules/.package-lock.json\n', 0o755);
  return root;
}

const freePort = () => new Promise((resolve, reject) => { const s = createServer(); s.once('error', reject); s.listen(0, '127.0.0.1', () => { const { port } = s.address(); s.close(() => resolve(port)); }); });

function run(root, args = [], env = {}) {
  const child = spawn('bash', [join(root, 'scripts/research-chat-up.sh'), ...args], {
    env: { ...process.env, RESEARCH_WORKSPACE_PORT: '', PATH: `${join(root, 'bin')}:${process.env.PATH}`, NPM_LOG: join(root, 'npm.log'), ...env },
    stdio: ['ignore', 'pipe', 'pipe'], detached: true, // its own process group, so cleanup reaches whatever it started
  });
  let out = '';
  child.stdout.on('data', c => { out += c; });
  child.stderr.on('data', c => { out += c; });
  const exited = new Promise(resolve => child.once('exit', code => resolve(code)));
  const address = new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(Error(`no address within 15 s:\n${out}`)), 15000);
    child.stdout.on('data', () => { const m = /Research workspace: (http:\/\/\S+)/.exec(out); if (m) { clearTimeout(timer); resolve(m[1]); } });
    exited.then(code => { clearTimeout(timer); reject(Error(`exited ${code} before printing an address:\n${out}`)); });
  });
  address.catch(() => {});
  const kill = () => { try { process.kill(-child.pid, 'SIGKILL'); } catch {} };
  return { child, exited, address, kill, output: () => out };
}

test('starts the desk on the port given by --port, prints its address, and stops on a signal', async () => {
  const root = await scratchTree(), port = await freePort(), r = run(root, ['--port', String(port)]);
  try {
    const url = await r.address;
    assert.equal(url, `http://127.0.0.1:${port}/stand-in-token/`);
    assert.match(r.output(), new RegExp(`Starting Research Chat on port ${port}\\. Press Ctrl-C to stop it\\.`));
    assert.match(r.output(), /stand-in cwd: .*\/web\/market-desk\n/, 'the desk runs from web/market-desk');
    assert.equal(await (await fetch(url)).text(), 'stand-in', 'the printed address opens');
    assert.equal(existsSync(join(root, 'npm.log')), false, 'installed packages are not reinstalled');
    r.child.kill('SIGTERM');
    const code = await Promise.race([r.exited, new Promise(resolve => setTimeout(() => resolve('still running after 5 s'), 5000))]);
    assert.equal(code, 0, 'the signal reaches the desk itself (the script hands over with exec)');
  } finally { r.kill(); await rm(root, { recursive: true, force: true }); }
});

test('takes the port from RESEARCH_WORKSPACE_PORT', async () => {
  const root = await scratchTree(), port = await freePort(), r = run(root, [], { RESEARCH_WORKSPACE_PORT: String(port) });
  try { assert.equal(await r.address, `http://127.0.0.1:${port}/stand-in-token/`); }
  finally { r.kill(); await rm(root, { recursive: true, force: true }); }
});

test('a fresh clone gets its packages installed once, from the lockfile, before the desk starts', async () => {
  const root = await scratchTree({ installed: false }), port = await freePort(), r = run(root, ['--port', String(port)]);
  try {
    await r.address;
    assert.match(r.output(), /Installing Research Chat's packages/);
    assert.equal(readFileSync(join(root, 'npm.log'), 'utf8'), `${join(root, 'web/research/core/json-runtime')} ci --no-audit --no-fund --loglevel=error\n`);
  } finally { r.kill(); await rm(root, { recursive: true, force: true }); }
});

test('refuses Node older than 24 with a plain reason, and starts nothing', async () => {
  const root = await scratchTree(), port = await freePort();
  writeFileSync(join(root, 'bin/node'), '#!/bin/sh\necho 22.11.0\n'); chmodSync(join(root, 'bin/node'), 0o755);
  const r = run(root, ['--port', String(port)]);
  try {
    assert.equal(await r.exited, 1);
    assert.match(r.output(), /needs Node 24 or newer; this machine has 22\.11\.0/);
    assert.doesNotMatch(r.output(), /Starting Research Chat/);
  } finally { r.kill(); await rm(root, { recursive: true, force: true }); }
});

test('refuses a port that is already taken, and a port that is not a number', async () => {
  const root = await scratchTree(), holder = createServer();
  await new Promise(resolve => holder.listen(0, '127.0.0.1', resolve));
  try {
    const taken = run(root, ['--port', String(holder.address().port)]);
    assert.equal(await taken.exited, 1);
    assert.match(taken.output(), new RegExp(`Port ${holder.address().port} is already in use`));
    assert.doesNotMatch(taken.output(), /Starting Research Chat/, 'nothing is started on a taken port');
    const bad = run(root, ['--port', 'abc']);
    assert.equal(await bad.exited, 2);
    assert.match(bad.output(), /must be a number from 1 to 65535/);
  } finally { holder.close(); await rm(root, { recursive: true, force: true }); }
});
