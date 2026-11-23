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
  // Grok's model list exits 0 either way and says which on its first line, as the real app did on 2026-11-22.
  const app = (name, [inside, outside, exit] = ['{"loggedIn": true}', '{"loggedIn": false}', 1]) => { const file = join(dir, name); writeFileSync(file, `#!/bin/sh\n[ -f ${JSON.stringify(flag)} ] && { echo '${inside}'; exit 0; }\necho '${outside}'; exit ${exit}\n`); chmodSync(file, 0o700); return file; };
  const child = spawn(process.execPath, [SERVER], { cwd: new URL('..', import.meta.url),
    env: { ...process.env, RESEARCH_HOME: dir, MARKET_DESK_HOME: dir, MARKET_DESK_RESEARCH_STORE: join(dir, 'fixture.sqlite'), RESEARCH_CODEX_BIN: app('codex'), RESEARCH_CLAUDE_BIN: app('claude'), RESEARCH_GROK_BIN: app('grok', ['You are logged in with grok.com.', 'You are not authenticated.', 0]), RESEARCH_LOGIN_CHECK: '1', RESEARCH_WORKSPACE_PORT: '0', IRONFLOW_HIP4_RESEARCH_DATASET: '', ANTHROPIC_API_KEY: '', OPENAI_API_KEY: '', XAI_API_KEY: '' }, stdio: ['ignore', 'pipe', 'pipe'] });
  try {
    let url, output = ''; for await (const chunk of child.stdout) { output += chunk; url = output.match(/http:\/\/127\.0\.0\.1:\d+\/[a-f0-9]+\//)?.[0]; if (url) break; } assert.ok(url, 'fixture: the server started');
    const status = async (query = '') => Object.fromEntries((await (await fetch(`${url}provider-status${query}`)).json()).providers.map(p => [p.id, p]));

    const before = await status();
    for (const [id, command] of [['codex', 'codex login'], ['claude', 'claude auth login'], ['grok-cli', 'grok login']]) {
      assert.equal(before[id].ready, false, `${id}: installed but signed out is not ready`);
      assert.equal(before[id].why, `Not signed in: connect it here, or run "${command}" in a terminal`);
      assert.deepEqual(before[id].sign_in, { command, installed: true }, `${id}: the page can show how to sign in`);
    }
    writeFileSync(flag, '');
    const after = await status('?refresh=1');
    assert.deepEqual([after.codex.ready, after.claude.ready, after['grok-cli'].ready], [true, true, true], 'checking again sees the sign-in without waiting for the cache');
    assert.equal(after.codex.why, undefined);
  } finally { child.kill(); rmSync(dir, { recursive: true, force: true }); }
});

// Signing in from the page (2026-11-22): "Connect" starts the app's own sign-in through the desk. Codex finishes when
// its browser step comes back; Claude takes the code its sign-in page shows, refuses a bad one with the app's own
// message, and either way the model is ready the moment the app reports signed in, with the account it names. Grok's
// device sign-in shows a code to confirm on its page, and once signed in a turn is answered through the Grok app.
// The stand-ins print a sign-in link like the real apps did that day and sign in by creating their flag file.
test('Connect starts the app\'s sign-in, takes Claude\'s code, and the connected account shows', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'research-connect-'));
  const script = (name, body) => { const file = join(dir, name); writeFileSync(file, `#!/bin/sh\n${body}\n`); chmodSync(file, 0o700); return file; };
  const codexFlag = join(dir, 'codex-in'), claudeFlag = join(dir, 'claude-in'), grokFlag = join(dir, 'grok-in');
  const codex = script('codex', `case "$*" in
  "login status") [ -f ${JSON.stringify(codexFlag)} ] && { echo "Logged in using ChatGPT"; exit 0; }; echo "Not logged in"; exit 1;;
  "login") echo "Starting local login server on http://localhost:1455." >&2; echo "https://auth.example.test/oauth/authorize?client=codex" >&2; sleep 1; touch ${JSON.stringify(codexFlag)}; exit 0;;
esac; exit 9`);
  const claude = script('claude', `case "$*" in
  "auth status --json") [ -f ${JSON.stringify(claudeFlag)} ] && { echo '{"loggedIn": true, "email": "owner@example.test", "subscriptionType": "max"}'; exit 0; }; echo '{"loggedIn": false}'; exit 1;;
  "auth login --claudeai") echo "If the browser didn't open, visit: https://claude.example.test/oauth/authorize?client=claude"; printf 'Paste code here if prompted > '; read code; [ "$code" = "good#state" ] && { touch ${JSON.stringify(claudeFlag)}; echo "Login successful."; exit 0; }; echo "Login failed: Request failed with status code 400"; exit 1;;
esac; exit 9`);
  // Grok: `grok models` exits 0 and says it is not authenticated until signed in, then that it is logged in; the device sign-in prints its link and code
  // on standard error like the real app did; a headless turn prints the Messages stream with the structured answer.
  const grok = script('grok', `case "$*" in
  "models") if [ -f ${JSON.stringify(grokFlag)} ]; then echo "You are logged in with grok.com."; else echo "You are not authenticated."; fi; echo "Default model: grok-4.7"; exit 0;;
  "login --device-auth") printf '\\nTo sign in, open this URL in your browser:\\n\\n  https://accounts.example.test/oauth2/device?user_code=WXYZ-2345\\n\\nConfirm this code in your browser:\\n\\n  WXYZ-2345\\n' >&2; sleep 1; touch ${JSON.stringify(grokFlag)}; exit 0;;
  *--prompt-file*) echo '{"type":"system","subtype":"init","model":"grok-4.6"}'; echo '{"type":"result","subtype":"success","is_error":false,"result":"","structured_output":{"content":"Grok answered from its plan.","tool_calls":[]},"usage":{"input_tokens":5,"cache_read_input_tokens":0,"cache_creation_input_tokens":0,"output_tokens":3}}'; exit 0;;
esac; exit 9`);
  const child = spawn(process.execPath, [SERVER], { cwd: new URL('..', import.meta.url),
    env: { ...process.env, RESEARCH_HOME: dir, MARKET_DESK_HOME: dir, MARKET_DESK_RESEARCH_STORE: join(dir, 'fixture.sqlite'), RESEARCH_CODEX_BIN: codex, RESEARCH_CLAUDE_BIN: claude, RESEARCH_GROK_BIN: grok, RESEARCH_LOGIN_CHECK: '1', RESEARCH_WORKSPACE_PORT: '0', IRONFLOW_HIP4_RESEARCH_DATASET: '', ANTHROPIC_API_KEY: '', OPENAI_API_KEY: '', XAI_API_KEY: '' }, stdio: ['ignore', 'pipe', 'pipe'] });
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

    assert.equal((await status())['grok-cli'].label, 'Grok');
    assert.deepEqual(await signIn({ provider: 'grok-cli' }), { url: 'https://accounts.example.test/oauth2/device?user_code=WXYZ-2345', needs_code: false, user_code: 'WXYZ-2345', ready: false }, 'Grok: its link and the code to confirm there');
    let grokNow; for (let i = 0; i < 40 && !(grokNow = (await status())['grok-cli']).ready; i++) await new Promise(r => setTimeout(r, 100));
    assert.equal(grokNow.ready, true, 'Grok is ready once its code is confirmed, without a check-again click');
    const asked = await fetch(`${url}ask`, { method: 'POST', headers: { 'content-type': 'application/json', origin: new URL(url).origin }, body: JSON.stringify({ thread_id: '7d1f2a3b-4c5d-4e6f-8a9b-0c1d2e3f4a5b', question: 'Anything to report?', provider: 'grok-cli' }) });
    const events = (await asked.text()).trim().split('\n').map(JSON.parse);
    assert.ok(events.some(e => e.type === 'answer' && /Grok answered from its plan/.test(e.text)), `a turn on Grok is answered through the Grok app: ${JSON.stringify(events.filter(e => e.type === 'error')).slice(0, 300)}`);

    // A sign-in nobody finishes does not keep a stopping desk alive.
    rmSync(claudeFlag); await signIn({ provider: 'claude' });
    const exited = new Promise(resolve => child.once('exit', () => resolve(true)));
    child.kill('SIGTERM');
    assert.equal(await Promise.race([exited, new Promise(resolve => setTimeout(() => resolve(false), 8000))]), true, 'the desk stopped with a sign-in still waiting for its code');
  } finally { child.kill(); rmSync(dir, { recursive: true, force: true }); }
});
