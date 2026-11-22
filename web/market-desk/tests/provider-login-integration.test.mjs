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
      assert.equal(before[id].why, `Not signed in: connect it here, or run "${command}" in a terminal`);
      assert.deepEqual(before[id].sign_in, { command, installed: true }, `${id}: the page can show how to sign in`);
    }
    writeFileSync(flag, '');
    const after = await status('?refresh=1');
    assert.deepEqual([after.codex.ready, after.claude.ready], [true, true], 'checking again sees the sign-in without waiting for the cache');
    assert.equal(after.codex.why, undefined);
  } finally { child.kill(); rmSync(dir, { recursive: true, force: true }); }
});

// Signing in from the page (2026-11-22): "Connect" starts the app's own sign-in through the desk. Codex finishes when
// its browser step comes back; Claude takes the code its sign-in page shows, refuses a bad one with the app's own
// message, and either way the model is ready the moment the app reports signed in, with the account it names.
// The stand-ins print a sign-in link like the real apps did that day and sign in by creating their flag file.
test('Connect starts the app\'s sign-in, takes Claude\'s code, and the connected account shows', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'research-connect-'));
  const script = (name, body) => { const file = join(dir, name); writeFileSync(file, `#!/bin/sh\n${body}\n`); chmodSync(file, 0o700); return file; };
  const codexFlag = join(dir, 'codex-in'), claudeFlag = join(dir, 'claude-in');
  const codex = script('codex', `case "$*" in
  "login status") [ -f ${JSON.stringify(codexFlag)} ] && { echo "Logged in using ChatGPT"; exit 0; }; echo "Not logged in"; exit 1;;
  "login") echo "Starting local login server on http://localhost:1455." >&2; echo "https://auth.example.test/oauth/authorize?client=codex" >&2; sleep 1; touch ${JSON.stringify(codexFlag)}; exit 0;;
esac; exit 9`);
  const claude = script('claude', `case "$*" in
  "auth status --json") [ -f ${JSON.stringify(claudeFlag)} ] && { echo '{"loggedIn": true, "email": "owner@example.test", "subscriptionType": "max"}'; exit 0; }; echo '{"loggedIn": false}'; exit 1;;
  "auth login --claudeai") echo "If the browser didn't open, visit: https://claude.example.test/oauth/authorize?client=claude"; printf 'Paste code here if prompted > '; read code; [ "$code" = "good#state" ] && { touch ${JSON.stringify(claudeFlag)}; echo "Login successful."; exit 0; }; echo "Login failed: Request failed with status code 400"; exit 1;;
esac; exit 9`);
  const child = spawn(process.execPath, [SERVER], { cwd: new URL('..', import.meta.url),
    env: { ...process.env, RESEARCH_HOME: dir, MARKET_DESK_HOME: dir, MARKET_DESK_RESEARCH_STORE: join(dir, 'fixture.sqlite'), RESEARCH_CODEX_BIN: codex, RESEARCH_CLAUDE_BIN: claude, RESEARCH_LOGIN_CHECK: '1', RESEARCH_WORKSPACE_PORT: '0', IRONFLOW_HIP4_RESEARCH_DATASET: '', ANTHROPIC_API_KEY: '', OPENAI_API_KEY: '', XAI_API_KEY: '' }, stdio: ['ignore', 'pipe', 'pipe'] });
  try {
    let url, output = ''; for await (const chunk of child.stdout) { output += chunk; url = output.match(/http:\/\/127\.0\.0\.1:\d+\/[a-f0-9]+\//)?.[0]; if (url) break; } assert.ok(url, 'fixture: the server started');
    const status = async () => Object.fromEntries((await (await fetch(`${url}provider-status`)).json()).providers.map(p => [p.id, p]));
    const signIn = async body => (await fetch(`${url}sign-in`, { method: 'POST', headers: { 'content-type': 'application/json', origin: new URL(url).origin }, body: JSON.stringify(body) })).json();

    assert.deepEqual([(await status()).claude.ready, (await status()).codex.ready], [false, false], 'fixture: both start signed out');
    assert.deepEqual(await signIn({ provider: 'claude' }), { url: 'https://claude.example.test/oauth/authorize?client=claude', needs_code: true, ready: false }, 'Claude: its sign-in link, and it will ask for a code');
    assert.deepEqual((await status()).claude.sign_in.pending, { url: 'https://claude.example.test/oauth/authorize?client=claude', needs_code: true }, 'the waiting sign-in is in the status, so the page can redraw it');
    const bad = await signIn({ provider: 'claude', action: 'code', code: 'wrong' });
    assert.deepEqual([bad.finished, bad.ok, bad.message, bad.ready], [true, false, 'Login failed: Request failed with status code 400', false], 'a bad code fails with the app\'s own words');
    assert.equal((await status()).claude.sign_in.pending, undefined, 'a failed sign-in is no longer waiting');
    await signIn({ provider: 'claude' });
    const good = await signIn({ provider: 'claude', action: 'code', code: ' good#state\n' });
    assert.deepEqual([good.finished, good.ok, good.ready], [true, true, true], 'the right code signs Claude in and the model is ready at once');
    assert.deepEqual((await status()).claude.sign_in.account, { email: 'owner@example.test', plan: 'max' }, 'the status names the connected account');
    assert.equal((await signIn({ provider: 'claude' })).error, 'Claude is already signed in', 'a signed-in app is never signed in again, which would switch accounts');

    assert.deepEqual(await signIn({ provider: 'codex' }), { url: 'https://auth.example.test/oauth/authorize?client=codex', needs_code: false, ready: false }, 'Codex: its link, no code');
    let codexNow; for (let i = 0; i < 40 && !(codexNow = (await status()).codex).ready; i++) await new Promise(r => setTimeout(r, 100));
    assert.equal(codexNow.ready, true, 'Codex is ready once its sign-in comes back, without a check-again click');
    assert.deepEqual(codexNow.sign_in.account, { plan: 'ChatGPT' });
    assert.match((await signIn({ provider: 'nope' })).error, /no sign-in here/);

    // A sign-in nobody finishes does not keep a stopping desk alive.
    rmSync(claudeFlag); await signIn({ provider: 'claude' });
    const exited = new Promise(resolve => child.once('exit', () => resolve(true)));
    child.kill('SIGTERM');
    assert.equal(await Promise.race([exited, new Promise(resolve => setTimeout(() => resolve(false), 8000))]), true, 'the desk stopped with a sign-in still waiting for its code');
  } finally { child.kill(); rmSync(dir, { recursive: true, force: true }); }
});
