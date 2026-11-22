// Ready means signed in (cli-login.mjs through the real workspace server, 2026-11-22): an installed plan app that is
// signed out is not ready and says which command signs it in, and "check again" (?refresh=1) sees a sign-in at once.
// The apps are shell stand-ins that report signed in only once a flag file exists.
import assert from 'node:assert/strict';
import test from 'node:test';
import { spawn } from 'node:child_process';
import { chmodSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';

const SERVER = process.env.RESEARCH_SERVER_SCRIPT || new URL('../research/local-workspace-server.mjs', import.meta.url).pathname;

test('a signed-out plan app is not ready, names its sign-in, and a check again sees the sign-in', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'research-login-')), flag = join(dir, 'signed-in');
  const app = name => { const file = join(dir, name); writeFileSync(file, `#!/bin/sh\n[ -f ${JSON.stringify(flag)} ] && { echo '{"loggedIn": true}'; exit 0; }\necho '{"loggedIn": false}'; exit 1\n`); chmodSync(file, 0o700); return file; };
  const child = spawn(process.execPath, [SERVER], { cwd: new URL('..', import.meta.url),
    env: { ...process.env, RESEARCH_HOME: dir, MARKET_DESK_HOME: dir, MARKET_DESK_RESEARCH_STORE: join(dir, 'fixture.sqlite'), RESEARCH_CODEX_BIN: app('codex'), RESEARCH_CLAUDE_BIN: app('claude'), RESEARCH_LOGIN_CHECK: '1', RESEARCH_WORKSPACE_PORT: '0', IRONFLOW_HIP4_RESEARCH_DATASET: '', ANTHROPIC_API_KEY: '', OPENAI_API_KEY: '', XAI_API_KEY: '' }, stdio: ['ignore', 'pipe', 'pipe'] });
  try {
    let url, output = ''; for await (const chunk of child.stdout) { output += chunk; url = output.match(/http:\/\/127\.0\.0\.1:\d+\/[a-f0-9]+\//)?.[0]; if (url) break; } assert.ok(url, 'fixture: the server started');
    const status = async (query = '') => Object.fromEntries((await (await fetch(`${url}provider-status${query}`)).json()).providers.map(p => [p.id, p]));

    const before = await status();
    for (const [id, command] of [['codex', 'codex login'], ['claude', 'claude auth login']]) {
      assert.equal(before[id].ready, false, `${id}: installed but signed out is not ready`);
      assert.equal(before[id].why, `Not signed in: run "${command}" in a terminal, then check again`);
      assert.deepEqual(before[id].sign_in, { command, installed: true }, `${id}: the page can show how to sign in`);
    }
    writeFileSync(flag, '');
    const after = await status('?refresh=1');
    assert.deepEqual([after.codex.ready, after.claude.ready], [true, true], 'checking again sees the sign-in without waiting for the cache');
    assert.equal(after.codex.why, undefined);
  } finally { child.kill(); rmSync(dir, { recursive: true, force: true }); }
});
