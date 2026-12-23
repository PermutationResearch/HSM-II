// A hosted desk (RESEARCH_HOSTED=1, research/hosted-desk.mjs) through the real workspace server, behind a stand-in for
// the gateway's model proxy on 127.0.0.1 (2026-11-23). It is reached only at /<gateway secret>/ and only from the
// gateway's public origin; it offers the three gateway providers and no plan sign-in or key saving; its model calls
// carry the desk token and the turn's id and never a provider key; its tool lists hold none of the owner's own tools;
// and a 402 from the gateway ends the turn with the out-of-credits message. Every secret here is a made-up value.
import assert from 'node:assert/strict';
import test from 'node:test';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { createServer, request } from 'node:http';
import { mkdtempSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { isOwnerTool } from '../research/hosted-desk.mjs';

const SERVER = process.env.RESEARCH_SERVER_SCRIPT || new URL('../research/local-workspace-server.mjs', import.meta.url).pathname;
const SECRET = 'gateway-secret-not-real-0123456789abcdef';
const DESK_TOKEN = 'rdt_desk-token-not-real-0123456789abc';
const PUBLIC_ORIGIN = 'https://chat.example.test';
const ANSWER = JSON.stringify({ content: 'Nothing to report.', tool_calls: [] });

/** GET with a Host header fetch will not set. */
function get(port, path, host) {
  return new Promise((resolve, reject) => {
    const req = request({ host: '127.0.0.1', port, path, headers: { host } }, res => { res.resume(); res.on('end', () => resolve(res.statusCode)); });
    req.on('error', reject); req.end();
  });
}

test('a hosted desk is reached only through the gateway, thinks only on its desk token, and offers none of the owner\'s tools', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'research-hosted-')), seen = [];
  let mode = 'answer';
  const gateway = createServer(async (req, res) => {
    let raw = ''; for await (const c of req) raw += c;
    const body = JSON.parse(raw || '{}');
    seen.push({ path: req.url, headers: req.headers, tools: (body.tools ?? []).map(t => t.name) });
    res.setHeader('content-type', 'application/json');
    if (mode === 'refuse') { res.statusCode = 402; return res.end(JSON.stringify({ type: 'error', error: { type: 'billing_error', message: 'Out of Research Chat credits. Top up at https://gateway.test' } })); }
    // The first step loads two groups that hold owner tools, so the next request lists those groups' tools.
    if (mode === 'load') { mode = 'answer'; return res.end(JSON.stringify({ model: 'claude-opus-5-5', stop_reason: 'tool_use', content: [{ type: 'tool_use', id: 'toolu_1', name: 'load_tools', input: { groups: ['options', 'onchain'], why: 'fixture' } }], usage: { input_tokens: 20, output_tokens: 5 } })); }
    res.end(JSON.stringify({ model: 'claude-opus-5-5', stop_reason: 'end_turn', content: [{ type: 'text', text: ANSWER }], usage: { input_tokens: 20, output_tokens: 5 } }));
  });
  await new Promise(r => gateway.listen(0, '127.0.0.1', r));
  const env = {
    ...process.env, RESEARCH_HOME: dir, MARKET_DESK_HOME: dir, MARKET_DESK_RESEARCH_STORE: join(dir, 'fixture.sqlite'), RESEARCH_WORKSPACE_PORT: '0', IRONFLOW_HIP4_RESEARCH_DATASET: '',
    RESEARCH_CODEX_BIN: join(dir, 'no-such-codex'), RESEARCH_CLAUDE_BIN: join(dir, 'no-such-claude'), RESEARCH_GROK_BIN: join(dir, 'no-such-grok'),
    RESEARCH_HOSTED: '1', RESEARCH_GATEWAY_SECRET: SECRET, RESEARCH_DESK_TOKEN: DESK_TOKEN, RESEARCH_PUBLIC_ORIGIN: PUBLIC_ORIGIN,
    RESEARCH_MODEL_GATEWAY: `http://127.0.0.1:${gateway.address().port}/research/model`, RESEARCH_LISTEN_HOST: '127.0.0.1',
  };
  for (const name of ['RESEARCH_OWNER_DESK', 'ANTHROPIC_API_KEY', 'OPENAI_API_KEY', 'XAI_API_KEY', 'RESEARCH_OPENAI_API_KEY', 'RESEARCH_OPENAI_BASE_URL', 'RESEARCH_OPENAI_MODEL', 'RESEARCH_OLLAMA_MODEL',
    'RESEARCH_ANTHROPIC_BASE_URL', 'RESEARCH_GPT_BASE_URL', 'RESEARCH_GROK_BASE_URL', 'RESEARCH_ANTHROPIC_MODEL', 'RESEARCH_GPT_MODEL', 'RESEARCH_GROK_MODEL']) delete env[name];
  const child = spawn(process.execPath, [SERVER], { cwd: new URL('..', import.meta.url), env, stdio: ['ignore', 'pipe', 'pipe'] });
  let output = '';
  child.stdout.on('data', c => { output += c; }); child.stderr.on('data', c => { output += c; });
  try {
    let port; for (let i = 0; i < 600 && !port; i++) { port = output.match(/Research workspace \(hosted\): listening on 127\.0\.0\.1:(\d+)/)?.[1]; if (!port) await new Promise(r => setTimeout(r, 50)); }
    assert.ok(port, `fixture: the hosted desk started: ${output.slice(-500)}`);
    const base = `http://127.0.0.1:${port}/${SECRET}/`;
    const ask = async (provider, origin = PUBLIC_ORIGIN) => {
      const response = await fetch(base + 'ask', { method: 'POST', headers: { 'content-type': 'application/json', origin }, body: JSON.stringify({ thread_id: crypto.randomUUID(), provider, question: 'Anything to report?' }) });
      return { status: response.status, events: response.status === 200 ? (await response.text()).trim().split('\n').map(JSON.parse) : [] };
    };

    // Reached only at /<secret>/, whatever Host the gateway sends.
    assert.equal(await get(port, `/${SECRET}/`, 'desk.internal:8080'), 200);
    assert.equal(await get(port, `/${'x'.repeat(SECRET.length)}/`, 'desk.internal:8080'), 404);
    assert.equal(await get(port, '/vlab/callback?state=x&code=y', `127.0.0.1:${port}`), 404);

    // The three gateway providers, ready on the desk token; no plan sign-in.
    const status = await (await fetch(base + 'provider-status')).json();
    assert.deepEqual(status.providers.map(p => [p.id, p.ready, Boolean(p.sign_in)]), [['anthropic', true, false], ['gpt', true, false], ['grok', true, false]]);
    assert.equal(status.default, 'anthropic');
    assert.equal(JSON.stringify(status).includes(DESK_TOKEN), false, 'the status carries no token');
    const page = await (await fetch(base)).text();
    assert.equal(/data-provider="(codex|codex2|claude|grok-cli)"/.test(page), false, 'the page offers no plan app');
    assert.match(page, /data-provider="anthropic" aria-selected="true"/);

    // Plan sign-in and saving keys are refused, and so is a POST from any origin but the gateway's.
    for (const action of ['sign-in', 'provider-settings', 'provider-settings-clear']) {
      const refused = await fetch(base + action, { method: 'POST', headers: { 'content-type': 'application/json', origin: PUBLIC_ORIGIN }, body: JSON.stringify({ provider: 'claude', key: 'sk-ant-not-real-0123456789' }) });
      assert.equal(refused.status, 403, action);
    }
    assert.equal((await ask('anthropic', `http://127.0.0.1:${port}`)).status, 403, 'the loopback origin is not the gateway');

    // A turn: through the gateway on the desk token, with the turn's id; the owner's tools are in no tool list.
    mode = 'load';
    const turn = await ask('anthropic');
    assert.equal(turn.status, 200);
    assert.ok(turn.events.some(e => e.type === 'answer' && /Nothing to report/.test(e.text)), JSON.stringify(turn.events.filter(e => e.type === 'error')).slice(0, 300));
    assert.ok(seen.length >= 2, 'fixture: the model was asked again after loading the groups');
    for (const call of seen) {
      assert.equal(call.path, '/research/model/anthropic/messages');
      assert.equal(call.headers['x-api-key'], DESK_TOKEN, 'the desk token is the only key');
      assert.match(call.headers['x-research-turn'] ?? '', /^[\w.:-]+$/, 'each call names its turn');
    }
    const loaded = seen[1].tools;
    assert.ok(loaded.includes('options_open_interest') || loaded.includes('option_chain'), `fixture: the options group loaded: ${loaded.join(',')}`);
    const leaked = seen.flatMap(call => call.tools).filter(isOwnerTool);
    assert.deepEqual([...new Set(leaked)], [], 'no owner tool is offered');

    // A plan app is not a provider here.
    const codex = await ask('codex');
    assert.ok(codex.status !== 200 || codex.events.some(e => e.type === 'error'), 'codex is refused');

    // Out of credits: one plain message, no provider name.
    mode = 'refuse';
    const broke = await ask('anthropic');
    assert.ok(broke.events.some(e => e.type === 'error' && /Out of Research Chat credits: top up to keep researching\./.test(e.text)), JSON.stringify(broke.events.filter(e => e.type === 'error')).slice(0, 300));
    assert.equal(broke.events.some(e => /Claude|Anthropic|OpenAI|xAI|Grok/.test(String(e.text ?? ''))), false, 'no provider name');

    assert.equal(output.includes(SECRET) || output.includes(DESK_TOKEN), false, 'neither secret reaches the log');
  } finally {
    child.kill('SIGTERM'); if (child.exitCode === null) await once(child, 'exit');
    gateway.close(); rmSync(dir, { recursive: true, force: true });
  }
});
