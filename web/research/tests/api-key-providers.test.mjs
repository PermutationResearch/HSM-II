// The three key providers (Claude API, OpenAI API, xAI API) against a stand-in HTTP server on 127.0.0.1, never the real
// APIs (2026-11-23). A key makes its provider ready; a call reaches the provider's endpoint with its auth header; a
// missing key fails before any request, and a refused one says so without repeating the key or the provider's text.
// Every key here is a made-up test value.
import assert from 'node:assert/strict';
import test from 'node:test';
import { createServer } from 'node:http';
import { createProviders } from '../models/providers.mjs';

const KEY = 'test-key-not-real-0123456789';
const QUESTION = { messages: [{ role: 'system', content: 'S' }, { role: 'user', content: 'Q' }], tools: [] };
const REPLY = {
  '/v1/messages': { model: 'claude-opus-5-5', stop_reason: 'end_turn', content: [{ type: 'text', text: 'Claude says hi.' }], usage: { input_tokens: 12, output_tokens: 4 } },
  '/v1/responses': { status: 'completed', output: [{ type: 'message', content: [{ type: 'output_text', text: 'Responses says hi.' }] }], usage: { input_tokens: 12, output_tokens: 4 } },
};
// Each provider: its name, base-address variable, key variable, endpoint, and how its key must arrive.
const PROVIDERS = [
  { name: 'anthropic', baseEnv: 'RESEARCH_ANTHROPIC_BASE_URL', keyEnv: 'ANTHROPIC_API_KEY', path: '/v1/messages', model: 'claude-opus-5-5', auth: h => h['x-api-key'] === KEY && h['anthropic-version'] === '2026-10-21' && !h.authorization, text: 'Claude says hi.' },
  { name: 'gpt', baseEnv: 'RESEARCH_GPT_BASE_URL', keyEnv: 'OPENAI_API_KEY', path: '/v1/responses', model: 'gpt-6.2-sol', auth: h => h.authorization === `Bearer ${KEY}` && !h['x-api-key'], text: 'Responses says hi.' },
  { name: 'grok', baseEnv: 'RESEARCH_GROK_BASE_URL', keyEnv: 'XAI_API_KEY', path: '/v1/responses', model: 'grok-4.7', auth: h => h.authorization === `Bearer ${KEY}` && !h['x-api-key'], text: 'Responses says hi.' },
];

async function standIn(t, answer) {
  const seen = [];
  const server = createServer(async (req, res) => {
    let raw = ''; for await (const c of req) raw += c;
    seen.push({ method: req.method, path: req.url, headers: req.headers, body: JSON.parse(raw || '{}') });
    const [status, body] = answer(req);
    res.writeHead(status, { 'content-type': 'application/json' }).end(JSON.stringify(body));
  });
  await new Promise(r => server.listen(0, '127.0.0.1', r));
  t.after(() => server.close());
  return { seen, base: `http://127.0.0.1:${server.address().port}/v1` };
}

for (const p of PROVIDERS) {
  test(`${p.name}: a set key makes the provider ready, and a call reaches ${p.path} with the key in its auth header`, async t => {
    const { seen, base } = await standIn(t, req => [200, REPLY[req.url]]);
    assert.deepEqual(await createProviders({ env: { [p.baseEnv]: base } }).configured(p.name), { ok: false, why: `Needs a key (${p.keyEnv})` }, 'no key, not ready');
    const providers = createProviders({ env: { [p.keyEnv]: KEY, [p.baseEnv]: base } });
    assert.deepEqual(await providers.configured(p.name), { ok: true });
    const usage = [], reply = await providers.calls[p.name](QUESTION, { onUsage: u => usage.push(u) });
    assert.equal(reply.content, p.text);
    assert.equal(seen.length, 1);
    assert.deepEqual([seen[0].method, seen[0].path, seen[0].body.model], ['POST', p.path, p.model]);
    assert.ok(p.auth(seen[0].headers), `the key arrives the way ${p.name} expects: ${JSON.stringify(Object.keys(seen[0].headers))}`);
    assert.deepEqual([usage[0].input_tokens, usage[0].output_tokens], [12, 4], 'tokens are reported');
  });

  test(`${p.name}: a missing key fails before any request and names the variable`, async t => {
    const { seen, base } = await standIn(t, () => [200, {}]);
    await assert.rejects(createProviders({ env: { [p.baseEnv]: base } }).calls[p.name](QUESTION), new RegExp(`needs a key: save one under API keys, or set ${p.keyEnv}`));
    assert.equal(seen.length, 0, 'nothing was sent');
  });

  test(`${p.name}: a refused key says so, without the key or the provider's text`, async t => {
    // Providers quote part of the key in a 401 (OpenAI: "Incorrect API key provided: sk-…abcd").
    const { base } = await standIn(t, () => [401, { error: { type: 'authentication_error', message: `Incorrect API key provided: ${KEY.slice(0, 6)}****${KEY.slice(-4)}` } }]);
    const error = await createProviders({ env: { [p.keyEnv]: KEY, [p.baseEnv]: base } }).calls[p.name](QUESTION).then(() => null, e => e);
    assert.match(error?.message ?? '', new RegExp(`refused the key \\(HTTP 401\\): check it under API keys, or in ${p.keyEnv}`));
    assert.doesNotMatch(error.message, /Incorrect|\*\*\*\*|0123456789/);
  });

  test(`${p.name}: another HTTP error keeps the provider's reason but cuts key-shaped text from it`, async t => {
    const { base } = await standIn(t, () => [403, { error: { message: `Key ${KEY} (sk-abc****wxyz) may not use this model` } }]);
    const error = await createProviders({ env: { [p.keyEnv]: KEY, [p.baseEnv]: base } }).calls[p.name](QUESTION).then(() => null, e => e);
    assert.match(error?.message ?? '', /returned HTTP 403: Key \[key\] \[key\] may not use this model/);
    assert.equal(error.message.includes(KEY), false);
  });
}

// Through a credits gateway (hosted desks, 2026-11-23): the turn's id rides as x-research-turn, and the gateway's 402
// becomes one plain message without a provider name. A desk on its own key keeps the provider's 402 wording.
for (const p of PROVIDERS) {
  test(`${p.name}: a turn id rides as x-research-turn, and a credits gateway's 402 says the credits ran out`, async t => {
    const { seen, base } = await standIn(t, req => (req.headers['x-research-turn'] === 'refuse' ? [402, { error: { message: 'Out of Research Chat credits. Top up at https://gateway.test' } }] : [200, REPLY[req.url]]));
    const gateway = createProviders({ env: { [p.keyEnv]: KEY, [p.baseEnv]: base }, creditsGateway: true });
    await gateway.calls[p.name](QUESTION, { turnId: 'turn-0123' });
    assert.equal(seen[0].headers['x-research-turn'], 'turn-0123');
    await gateway.calls[p.name](QUESTION, { turnId: 'bad id with spaces' });
    assert.equal(seen[1].headers['x-research-turn'], undefined, 'an id outside the gateway\'s pattern is not sent');
    const error = await gateway.calls[p.name](QUESTION, { turnId: 'refuse' }).then(() => null, e => e);
    assert.equal(error?.message, 'Out of Research Chat credits: top up to keep researching.');
    const ownKey = await createProviders({ env: { [p.keyEnv]: KEY, [p.baseEnv]: base } }).calls[p.name](QUESTION, { turnId: 'refuse' }).then(() => null, e => e);
    assert.match(ownKey?.message ?? '', /returned HTTP 402/);
  });
}
