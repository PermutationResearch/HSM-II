// The workspace prints its address at start. Whatever starts it with output appended to a log file must not leave the
// access token in that file (2026-11-18: the token was in research-chat.log 73 times, in a file readable by other
// accounts). A terminal or a pipe still gets the whole address, which every launcher and test reads.
import assert from 'node:assert/strict';
import test from 'node:test';
import { closeSync, openSync, readFileSync } from 'node:fs';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { spawn } from 'node:child_process';

const SERVER = process.env.RESEARCH_SERVER_SCRIPT || new URL('../research/local-workspace-server.mjs', import.meta.url).pathname;
const ADDRESS = /Research workspace: (http:\/\/[^\s]+)/;
const env = dir => ({ ...process.env, RESEARCH_HOME: dir, MARKET_DESK_HOME: dir, PINECHART_PAPER_DIR: dir, MARKET_DESK_STORE: join(dir, 'harness.sqlite'), RESEARCH_WORKSPACE_PORT: '0' });
const stopChild = async child => { if (child && child.exitCode === null && !child.killed) { child.kill('SIGTERM'); await new Promise(r => child.once('exit', r)); } };

test('the start line in a log file names the token file, not the token, and the workspace still opens with it', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'research-start-file-')), log = join(dir, 'chat.log'), out = openSync(log, 'a');
  let child;
  try {
    child = spawn(process.execPath, [SERVER], { cwd: process.cwd(), env: env(dir), stdio: ['ignore', out, out] });
    let printed = null;
    for (let i = 0; i < 150 && !printed; i++) { await new Promise(r => setTimeout(r, 100)); if (child.exitCode !== null) throw Error(`Server exited ${child.exitCode}: ${readFileSync(log, 'utf8').slice(-500)}`); printed = ADDRESS.exec(readFileSync(log, 'utf8'))?.[1] ?? null; }
    assert.ok(printed, 'the server printed its address');
    const token = readFileSync(join(dir, 'research-workspace.token'), 'utf8').trim();
    assert.match(token, /^[0-9a-f]{48}$/);
    assert.equal(readFileSync(log, 'utf8').includes(token), false, 'the log does not hold the token');
    assert.match(printed, /^http:\/\/127\.0\.0\.1:\d+\/<research-workspace\.token>\/$/, 'the line says where the token is');
    const page = await fetch(printed.replace('<research-workspace.token>', token));
    assert.equal(page.status, 200, 'the address opens once the token from that file is put in');
  } finally { await stopChild(child); closeSync(out); await rm(dir, { recursive: true, force: true }); }
});

test('the start line on a pipe carries the whole address', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'research-start-pipe-'));
  let child;
  try {
    child = spawn(process.execPath, [SERVER], { cwd: process.cwd(), env: env(dir), stdio: ['ignore', 'pipe', 'pipe'] });
    let stderr = ''; child.stderr.on('data', chunk => { stderr += chunk; });
    const printed = await new Promise((resolve, reject) => { let text = ''; const timer = setTimeout(() => reject(Error('Server did not start')), 15000); child.on('error', reject); child.stdout.on('data', chunk => { text += chunk; const m = ADDRESS.exec(text); if (m) { clearTimeout(timer); resolve(m[1]); } }); child.on('exit', code => reject(Error(`Server exited ${code}: ${stderr.slice(-500)}`))); });
    const token = readFileSync(join(dir, 'research-workspace.token'), 'utf8').trim();
    assert.ok(printed.endsWith(`/${token}/`), 'a launcher reading the pipe gets an address it can open');
    assert.equal((await fetch(printed)).status, 200);
  } finally { await stopChild(child); await rm(dir, { recursive: true, force: true }); }
});
