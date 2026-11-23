// The workspace keeps its private address across restarts (2026-11-10): a new address on every start broke every open
// tab, whose task cards then never heard their tasks end. The token is owner-only in the desk home.
import test from 'node:test';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { mkdtempSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

async function startOnce(home) {
  const child = spawn(process.execPath, [process.env.RESEARCH_SERVER_SCRIPT || 'research/local-workspace-server.mjs'], { cwd: new URL('..', import.meta.url), env: { ...process.env, MARKET_DESK_HOME: home, MARKET_DESK_RESEARCH_STORE: join(home, 'store.sqlite'), RESEARCH_WORKSPACE_PORT: '0', RESEARCH_METRICS_PORT: '', IRONFLOW_HIP4_RESEARCH_DATASET: '' }, stdio: ['ignore', 'pipe', 'pipe'] });
  try {
    let out = '';
    for await (const chunk of child.stdout) { out += chunk; const m = out.match(/http:\/\/127\.0\.0\.1:\d+(\/[a-f0-9]+\/)/); if (m) return m[1]; }
    throw new Error('the workspace printed no address');
  } finally { child.kill('SIGTERM'); }
}

test('a restart keeps the same private address; the token file is owner-only; a bad file is replaced', async t => {
  const home = mkdtempSync(join(tmpdir(), 'ws-address-')); t.after(() => rmSync(home, { recursive: true, force: true }));
  const first = await startOnce(home), second = await startOnce(home);
  assert.equal(second, first, 'the same root after a restart');
  assert.equal(statSync(join(home, 'research-workspace.token')).mode & 0o777, 0o600);
  writeFileSync(join(home, 'research-workspace.token'), 'not a token');
  assert.notEqual(await startOnce(home), first, 'a malformed token file is replaced with a new address');
});
