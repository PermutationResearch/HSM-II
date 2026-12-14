import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { copyFileSync, cpSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const desk = fileURLToPath(new URL('../', import.meta.url));
const fixture = mkdtempSync(join(tmpdir(), 'market-desk-startup-'));
const root = join(fixture, 'market-desk');
const runtime = join(root, 'runtime');
const secret = join(runtime, 'session-secret');
function start() {
  const child = spawnSync(process.execPath, ['--input-type=module', '-e', 'await import("./server.mjs")'], {
    cwd: root, encoding: 'utf8', timeout: 10000,
    env: { HOME: root, MARKET_DESK_HOME: join(root, 'home'), RPC_DISABLED: '1', DEMO_MODE: '0', CAPTURE_DB_PATH: '' },
  });
  assert.ifError(child.error);
  assert.equal(child.status, 0, child.stderr);
}

try {
  // Never start against an operator's existing SQLite database or session secret.
  mkdirSync(root);
  cpSync(join(desk, 'data'), join(root, 'data'), { recursive: true });
  mkdirSync(join(fixture, 'research/core'), { recursive: true });
  copyFileSync(join(desk, '../research/core/mcp-rpc.mjs'), join(fixture, 'research/core/mcp-rpc.mjs'));
  for (const name of readdirSync(desk).filter(name => name.endsWith('.mjs'))) {
    copyFileSync(join(desk, name), join(root, name));
  }
  assert.equal(existsSync(runtime), false);
  start();
  assert.ok(statSync(join(runtime, 'participants.sqlite')).size > 0);
  assert.equal(statSync(runtime).mode & 0o077, 0);
  assert.equal(statSync(secret).mode & 0o077, 0);
  const initial = readFileSync(secret);
  assert.equal(initial.length, 64);
  start();
  assert.ok(initial.equals(readFileSync(secret)), 'the second launch must preserve existing sessions');
  console.log('Market Desk creates private runtime storage and retains the session secret on restart');
} finally {
  rmSync(fixture, { recursive: true, force: true });
}
