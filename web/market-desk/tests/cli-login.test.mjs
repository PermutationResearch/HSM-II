// Sign-in checks for the plan apps (cli-login.mjs, 2026-11-22): the state comes from each app's own status command,
// is read in the background and never blocks, and an app that cannot be asked counts as unknown, not signed out.
// The apps are shell stand-ins that answer like `codex login status` and `claude auth status --json` did that day.
import test from 'node:test';
import assert from 'node:assert/strict';
import { chmodSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { createLoginWatch, SIGN_IN } from '../research/cli-login.mjs';

const dir = mkdtempSync(join(tmpdir(), 'cli-login-'));
const app = (name, body) => { const file = join(dir, name); writeFileSync(file, `#!/bin/sh\n${body}\n`); chmodSync(file, 0o700); return file; };
const codexIn = app('codex-in', '[ "$1 $2" = "login status" ] || exit 9; echo "Logged in using ChatGPT"');
const codexOut = app('codex-out', 'echo "Not logged in"; exit 1');
const claudeOut = app('claude-out', '[ "$1 $2 $3" = "auth status --json" ] || exit 9; echo \'{"loggedIn": false, "authMethod": "none"}\'; exit 1');
const claudeOddZero = app('claude-odd', 'echo \'{"loggedIn": false}\'');
const claudeKey = app('claude-key', '[ -z "$ANTHROPIC_API_KEY" ] && echo \'{"loggedIn": true}\' || { echo \'{"loggedIn": true, "authMethod": "api-key"}\'; exit 3; }');
test.after(() => rmSync(dir, { recursive: true, force: true }));

test('each app\'s own status decides; until it answers the state is unknown', async () => {
  const watch = createLoginWatch({ command: name => ({ codex: codexIn, claude: claudeOut })[name] });
  assert.equal(watch.state('codex'), 'unknown', 'nothing is known before the first check answers, and the call does not wait');
  assert.equal(await watch.refresh('codex'), 'signed_in');
  assert.equal(watch.state('codex'), 'signed_in');
  assert.equal(await watch.refresh('claude'), 'signed_out');
  assert.equal(await createLoginWatch({ command: () => codexOut }).refresh('codex'), 'signed_out');
  assert.equal(await createLoginWatch({ command: () => claudeOddZero }).refresh('claude'), 'signed_out', 'Claude saying loggedIn false is believed even on exit 0');
  assert.deepEqual(SIGN_IN, { codex: 'codex login', claude: 'claude auth login', 'grok-cli': 'grok login' });
});

// The Grok app has no status command: `grok models` printed "You are not authenticated." and exited 0 on a signed-out
// home (2026-11-22). That line marks signed out; the same listing without it counts as signed in, with an API key
// kept away from the check as the desk's calls keep it away from the app.
test('Grok is signed out when its model list says it is not authenticated, even on exit 0', async () => {
  const grok = app('grok', '[ "$1" = "models" ] || exit 9; [ -n "$XAI_API_KEY" ] && exit 4; [ -f "$0.in" ] || echo "You are not authenticated."; printf "\\nDefault model: grok-4.6\\n"');
  const watch = createLoginWatch({ command: () => grok, env: { ...process.env, XAI_API_KEY: 'xai-test' } });
  assert.equal(await watch.refresh('grok-cli'), 'signed_out');
  writeFileSync(`${grok}.in`, '');
  assert.equal(await watch.refresh('grok-cli'), 'signed_in');
});

test('an app that cannot be asked is unknown, never signed out, and the plan check ignores an API key', async () => {
  assert.equal(await createLoginWatch({ command: () => join(dir, 'missing') }).refresh('codex'), 'unknown');
  assert.equal(await createLoginWatch({ command: () => app('slow', 'sleep 5'), timeoutMs: 200 }).refresh('codex'), 'unknown', 'a check that hangs is cut off');
  assert.equal(await createLoginWatch({ command: () => claudeKey, env: { ...process.env, ANTHROPIC_API_KEY: 'sk-test' } }).refresh('claude'), 'signed_in', 'ANTHROPIC_API_KEY is not passed to the check');
});

test('a known state is re-checked in the background once it is older than the cache', async () => {
  let clock = 0, file = codexIn;
  const watch = createLoginWatch({ command: () => file, ttlMs: 1000, now: () => clock });
  await watch.refresh('codex'); file = codexOut;
  assert.equal(watch.state('codex'), 'signed_in', 'inside the cache nothing is re-run');
  clock = 1500; assert.equal(watch.state('codex'), 'signed_in', 'a stale state is still returned at once');
  await watch.refresh('codex'); assert.equal(watch.state('codex'), 'signed_out', 'the background check updated it');
});
