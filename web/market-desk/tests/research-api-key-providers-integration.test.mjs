// Keys set in the desk's environment, through the real workspace server (2026-11-23): the Claude API, OpenAI API and
// xAI API each show as ready on /provider-status with their key read from the environment, a question asked on each
// reaches that provider's endpoint with its key in the right header, and a refused key ends the turn with a message
// that says so and carries no key. The three APIs are one stand-in server on 127.0.0.1; the keys are made-up values.
import assert from 'node:assert/strict';
import test from 'node:test';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { createServer } from 'node:http';
import { mkdtempSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';

const SERVER = process.env.RESEARCH_SERVER_SCRIPT || new URL('../research/local-workspace-server.mjs', import.meta.url).pathname;
const KEYS = { anthropic: 'test-claude-key-not-real-0123', gpt: 'test-openai-key-not-real-4567', grok: 'test-xai-key-not-real-89ab' };
const ANSWER = JSON.stringify({ content: 'Nothing to report.', tool_calls: [] });

test('environment keys make the three API providers ready, each answers through its own endpoint, and a refused key says so', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'research-api-keys-')), seen = [];
  let refuse = false;
  const api = createServer(async (req, res) => {
    let raw = ''; for await (const c of req) raw += c;
    const [, provider, ...rest] = req.url.split('/'), path = `/${rest.join('/')}`;
    seen.push({ provider, path, headers: req.headers, model: JSON.parse(raw || '{}').model });
    res.setHeader('content-type', 'application/json');
    if (refuse) { res.statusCode = 401; return res.end(JSON.stringify({ error: { message: 'Incorrect API key provided: test-o****4567' } })); }
    if (path === '/v1/messages') return res.end(JSON.stringify({ model: 'claude-opus-5-5', stop_reason: 'end_turn', content: [{ type: 'text', text: ANSWER }], usage: { input_tokens: 20, output_tokens: 5 } }));
    res.end(JSON.stringify({ status: 'completed', output: [{ type: 'message', content: [{ type: 'output_text', text: ANSWER }] }], usage: { input_tokens: 20, output_tokens: 5 } }));
  });
  await new Promise(r => api.listen(0, '127.0.0.1', r));
  const base = name => `http://127.0.0.1:${api.address().port}/${name}/v1`;
  const env = { ...process.env, RESEARCH_HOME: dir, MARKET_DESK_HOME: dir, MARKET_DESK_RESEARCH_STORE: join(dir, 'fixture.sqlite'), RESEARCH_WORKSPACE_PORT: '0', IRONFLOW_HIP4_RESEARCH_DATASET: '',
    RESEARCH_CODEX_BIN: join(dir, 'no-such-codex'), RESEARCH_CLAUDE_BIN: join(dir, 'no-such-claude'), RESEARCH_GROK_BIN: join(dir, 'no-such-grok'),
    ANTHROPIC_API_KEY: KEYS.anthropic, OPENAI_API_KEY: KEYS.gpt, XAI_API_KEY: KEYS.grok,
    RESEARCH_ANTHROPIC_BASE_URL: base('anthropic'), RESEARCH_GPT_BASE_URL: base('gpt'), RESEARCH_GROK_BASE_URL: base('grok') };
  for (const name of ['RESEARCH_ANTHROPIC_MODEL', 'RESEARCH_GPT_MODEL', 'RESEARCH_GROK_MODEL', 'RESEARCH_OPENAI_API_KEY', 'RESEARCH_OPENAI_BASE_URL', 'RESEARCH_OPENAI_MODEL', 'RESEARCH_OLLAMA_MODEL', 'RESEARCH_MEMORY_PROVIDER', 'RESEARCH_LOOP_PROVIDER', 'RESEARCH_REPORT_PROVIDER']) delete env[name];
  const child = spawn(process.execPath, [SERVER], { cwd: new URL('..', import.meta.url), env, stdio: ['ignore', 'pipe', 'pipe'] });
  try {
    let url, output = ''; for await (const chunk of child.stdout) { output += chunk; url = output.match(/http:\/\/127\.0\.0\.1:\d+\/[a-f0-9]+\//)?.[0]; if (url) break; } assert.ok(url, 'fixture: the server started');
    const origin = new URL(url).origin;
    const ask = async (provider, thread_id) => (await (await fetch(url + 'ask', { method: 'POST', headers: { 'content-type': 'application/json', origin }, body: JSON.stringify({ thread_id, provider, question: 'Anything to report?' }) })).text()).trim().split('\n').map(JSON.parse);

    const status = await (await fetch(url + 'provider-status')).json(), of = id => status.providers.find(p => p.id === id);
    for (const id of ['anthropic', 'gpt', 'grok']) assert.deepEqual([id, of(id).ready, of(id).key, of(id).why], [id, true, 'environment', undefined], `${id} is ready on its environment key`);
    assert.equal(JSON.stringify(status).match(/not-real/), null, 'the status carries no key');
    const page = await (await fetch(url)).text();
    for (const id of ['anthropic', 'gpt', 'grok']) assert.ok(page.includes(`data-provider="${id}"`), `the page offers ${id}`);

    const threads = { anthropic: '0d9a3c1e-5b7f-4c2a-8e61-3f0b9d2a7c41', gpt: '6e2f8a40-1c3d-4b5e-9f70-a1b2c3d4e5f6', grok: '9c8b7a65-4d3e-4f2a-8b1c-0d9e8f7a6b5c' };
    for (const id of ['anthropic', 'gpt', 'grok']) {
      const events = await ask(id, threads[id]);
      assert.ok(events.some(e => e.type === 'answer' && /Nothing to report/.test(e.text)), `${id} answered: ${JSON.stringify(events.filter(e => e.type === 'error')).slice(0, 300)}`);
    }
    const by = id => seen.filter(r => r.provider === id);
    assert.ok(by('anthropic').length > 0 && by('anthropic').every(r => r.path === '/v1/messages' && r.headers['x-api-key'] === KEYS.anthropic && r.headers['anthropic-version'] === '2026-10-21' && r.model === 'claude-opus-5-5'), 'the Claude API got its key in x-api-key');
    assert.ok(by('gpt').length > 0 && by('gpt').every(r => r.path === '/v1/responses' && r.headers.authorization === `Bearer ${KEYS.gpt}` && r.model === 'gpt-6.2-sol'), 'the OpenAI API got its own key as a bearer token');
    assert.ok(by('grok').length > 0 && by('grok').every(r => r.path === '/v1/responses' && r.headers.authorization === `Bearer ${KEYS.grok}` && r.model === 'grok-4.7'), 'the xAI API got its own key as a bearer token');

    refuse = true;
    const events = await ask('gpt', '2a4c6e80-9b1d-4f3a-8c5e-7d9f1b3a5c70'), error = events.find(e => e.type === 'error');
    assert.match(error?.text ?? '', /OpenAI API refused the key \(HTTP 401\): check it under API keys, or in OPENAI_API_KEY/);
    assert.equal(JSON.stringify(events).match(/not-real|\*\*\*\*|Incorrect/), null, 'no key and no provider text reach the page');
  } finally { child.kill('SIGTERM'); if (child.exitCode === null) await once(child, 'exit'); api.close(); rmSync(dir, { recursive: true, force: true }); }
});
