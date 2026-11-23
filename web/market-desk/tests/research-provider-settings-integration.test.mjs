// A key-only desk through the real workspace server (provider-settings.mjs, 2026-11-18): a person saves the settings
// of an OpenAI-compatible server in the page, the provider becomes ready without a restart, a question is answered
// through it with the key in the Authorization header, and the key is never sent back or written to the settings
// file. The model server is a local fixture; the secret store is a file because the test runner is detected, so the
// real Keychain is never touched. The key is a made-up test value.
import assert from 'node:assert/strict';
import test from 'node:test';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { createServer } from 'node:http';
import { mkdtempSync, readFileSync, readdirSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';

const SERVER = process.env.RESEARCH_SERVER_SCRIPT || new URL('../research/local-workspace-server.mjs', import.meta.url).pathname;
const TEST_KEY = 'test-key-not-real-0123456789';

test('a saved key makes its provider ready at once, answers a question, and never comes back out', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'research-provider-')), seen = [];
  const model = createServer(async (req, res) => { let b = ''; for await (const c of req) b += c; seen.push({ path: req.url, authorization: req.headers.authorization, model: JSON.parse(b).model });
    res.setHeader('content-type', 'application/json'); res.end(JSON.stringify({ choices: [{ message: { role: 'assistant', content: JSON.stringify({ content: 'Nothing to report.', tool_calls: [] }) } }], usage: { prompt_tokens: 10, completion_tokens: 3 } })); });
  await new Promise(r => model.listen(0, '127.0.0.1', r));
  const env = { ...process.env, RESEARCH_HOME: dir, MARKET_DESK_HOME: dir, MARKET_DESK_RESEARCH_STORE: join(dir, 'fixture.sqlite'), RESEARCH_WORKSPACE_PORT: '0', IRONFLOW_HIP4_RESEARCH_DATASET: '', RESEARCH_CODEX_BIN: join(dir, 'no-such-codex'), RESEARCH_CLAUDE_BIN: join(dir, 'no-such-claude'), RESEARCH_GROK_BIN: join(dir, 'no-such-grok'),
    // A closed local port: the Claude API key saved below is a test value and must never reach a real address.
    RESEARCH_ANTHROPIC_BASE_URL: 'http://127.0.0.1:9/v1', RESEARCH_GPT_BASE_URL: 'http://127.0.0.1:9/v1', RESEARCH_GROK_BASE_URL: 'http://127.0.0.1:9/v1' };
  for (const name of ['ANTHROPIC_API_KEY', 'OPENAI_API_KEY', 'XAI_API_KEY', 'RESEARCH_ANTHROPIC_MODEL', 'RESEARCH_GPT_MODEL', 'RESEARCH_GROK_MODEL', 'RESEARCH_OPENAI_API_KEY', 'RESEARCH_OPENAI_BASE_URL', 'RESEARCH_OPENAI_MODEL', 'RESEARCH_OLLAMA_MODEL', 'RESEARCH_MEMORY_PROVIDER', 'RESEARCH_LOOP_PROVIDER']) delete env[name];
  const child = spawn(process.execPath, [SERVER], { cwd: new URL('..', import.meta.url), env, stdio: ['ignore', 'pipe', 'pipe'] });
  try {
    let url, output = ''; for await (const chunk of child.stdout) { output += chunk; url = output.match(/http:\/\/127\.0\.0\.1:\d+\/[a-f0-9]+\//)?.[0]; if (url) break; } assert.ok(url, 'fixture: the server started');
    const origin = new URL(url).origin, post = (path, body, headers = { origin }) => fetch(url + path, { method: 'POST', headers: { 'content-type': 'application/json', ...headers }, body: JSON.stringify(body) });
    const status = async () => (await fetch(url + 'provider-status')).json(), of = (s, id) => s.providers.find(p => p.id === id);

    const before = await status();
    assert.deepEqual(before.providers.map(p => [p.id, p.ready]), [['codex', false], ['claude', false], ['grok-cli', false], ['anthropic', false], ['openai', false], ['gpt', false], ['grok', false], ['ollama', false]], 'a machine with no subscription tool and no key has nothing ready');
    assert.deepEqual([of(before, 'grok').why, of(before, 'grok').key, of(before, 'grok').defaults], ['Needs a key', 'none', { model: 'grok-4.7' }], 'the xAI API asks only for a key and shows its default model');
    assert.match(of(before, 'codex').why, /command was not found on this computer/);
    assert.equal(of(before, 'openai').key, 'none');
    assert.equal(before.default, 'codex', 'with nothing ready the old default stands');

    assert.equal((await post('provider-settings', { provider: 'openai', key: TEST_KEY, base_url: `http://127.0.0.1:${model.address().port}/v1`, model: 'fixture-model' }, {})).status, 403, 'a request without the page\'s origin is refused');
    const refused = await post('provider-settings', { provider: 'openai', key: 'has a space', base_url: 'http://127.0.0.1:1/v1', model: 'm' });
    assert.equal(refused.status, 400); assert.match((await refused.json()).error, /one line of 8 to 400 characters/);
    const saved = await post('provider-settings', { provider: 'openai', key: TEST_KEY, base_url: `http://127.0.0.1:${model.address().port}/v1`, model: 'fixture-model' }), after = await saved.json();
    assert.equal(saved.status, 200, JSON.stringify(after).slice(0, 200));
    assert.equal(of(after, 'openai').ready, true, 'ready without a restart');
    assert.equal(of(after, 'openai').key, 'stored');
    assert.equal(after.default, 'openai', 'a key-only desk now defaults to its key provider');
    assert.equal(JSON.stringify(after).includes(TEST_KEY), false, 'the response does not carry the key');
    assert.equal(JSON.stringify(await status()).includes(TEST_KEY), false, 'nor does the status');
    assert.equal(readFileSync(join(dir, 'provider-settings.json'), 'utf8').includes(TEST_KEY), false, 'nor the settings file');
    assert.ok((await (await fetch(url)).text()).includes('data-provider="openai"'), 'the page now offers the provider');

    // The Claude API path: a saved key alone makes it ready, with no package to install.
    const claude = of(await (await post('provider-settings', { provider: 'anthropic', key: TEST_KEY })).json(), 'anthropic');
    assert.deepEqual([claude.key, claude.ready], ['stored', true]);
    // Cleared before asking: the Claude API comes before the OpenAI-compatible server in the default order.
    await post('provider-settings-clear', { provider: 'anthropic' });

    // A question with no provider named goes to the key provider, with the key in the header.
    const asked = await post('ask', { thread_id: '5b0c6e0e-1d1c-4c58-9f0f-0b6d7f3a2c11', question: 'Anything to report?' }), events = (await asked.text()).trim().split('\n').map(JSON.parse);
    assert.ok(events.some(e => e.type === 'done'), `fixture: the turn ran to its end: ${JSON.stringify(events.filter(e => e.type === 'error')).slice(0, 300)}`);
    assert.ok(events.some(e => e.type === 'answer' && /Nothing to report/.test(e.text)), 'the answer came from the fixture model');
    assert.ok(seen.length > 0 && seen.every(r => r.path === '/v1/chat/completions' && r.authorization === `Bearer ${TEST_KEY}` && r.model === 'fixture-model'), 'every model call went to the saved server with the saved key');

    // Removing it takes effect at once, and nothing under the home folder still holds the key.
    const cleared = await (await post('provider-settings-clear', { provider: 'openai' })).json();
    assert.equal(of(cleared, 'openai').ready, false); assert.equal(of(cleared, 'openai').key, 'none');
    const holds = (folder, depth = 0) => readdirSync(folder, { withFileTypes: true }).some(e => { const p = join(folder, e.name); if (e.isDirectory()) return depth < 3 && holds(p, depth + 1); try { return e.isFile() && readFileSync(p).includes(TEST_KEY); } catch { return false; } });
    assert.equal(holds(dir), false, 'no file left in the home folder, databases included, contains the key');
  } finally { child.kill('SIGTERM'); if (child.exitCode === null) await once(child, 'exit'); model.close(); rmSync(dir, { recursive: true, force: true }); }
});
