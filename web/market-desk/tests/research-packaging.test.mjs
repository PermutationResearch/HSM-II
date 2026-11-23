// Packaging brief §10, checked from the host: one home, a provider interface, source manifests that feed the host's
// tool registry and the tool map, a library entry (web/research/core/index.mjs) that imports nothing outside the
// package, a package.json that declares exactly what it imports, a footprint budget, and the doctor.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync, mkdirSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { readManifests, renderIndex } from '../../research/core/build-source-index.mjs';
import { SOURCE_MANIFESTS } from '../../research/sources/index.mjs';
import { GROUPS, groupOf } from '../../research/core/tool-map.mjs';
import { researchHome, ensureHome } from '../../research/core/research-home.mjs';
import { createProviders, toOpenAIMessages, toAnthropicRequest, fromAnthropic, toResponsesRequest } from '../../research/models/providers.mjs';
import { createProviderRouter } from '../research/provider-fallback.mjs';
import { runDoctor } from '../../research/core/doctor.mjs';
import { createResearchDesk } from '../../research/core/index.mjs';
import { researchTools } from '../research-mcp.mjs';

const PKG = fileURLToPath(new URL('../../research/', import.meta.url)), CORE = join(PKG, 'core/');
const temp = t => { const d = mkdtempSync(join(tmpdir(), 'pack-')); t.after(() => rmSync(d, { recursive: true, force: true })); return d; };

test('the home: RESEARCH_HOME first, then MARKET_DESK_HOME, then ~/.market-desk; created owner-only', t => {
  assert.equal(researchHome({ RESEARCH_HOME: '/a', MARKET_DESK_HOME: '/b' }), '/a');
  assert.equal(researchHome({ MARKET_DESK_HOME: '/b' }), '/b');
  assert.match(researchHome({}), /\.market-desk$/);
  const home = join(temp(t), 'h');
  mkdirSync(home, { mode: 0o755 });
  ensureHome(home);
  assert.equal(statSync(home).mode & 0o777, 0o700);
});

test('source manifests: every source module has one, the generated index is current, and their tools join one group each', () => {
  const manifests = readManifests();
  assert.equal(readFileSync(join(PKG, 'sources/index.mjs'), 'utf8'), renderIndex(manifests), 'run node web/research/core/build-source-index.mjs');
  const sources = readdirSync(join(PKG, 'sources'), { withFileTypes: true }).filter(d => d.isDirectory());
  assert.equal(manifests.length, sources.length, 'every source folder has a manifest');
  const modules = SOURCE_MANIFESTS.map(m => m.module.replace('./', ''));
  for (const f of ['kalshi.mjs', 'morpho.mjs', 'coinbase.mjs', 'thelma.mjs', 'robinhood-chain.mjs', 'market-data.mjs']) assert.ok(modules.includes(f), `${f} has a manifest`);
  assert.ok(sources.length > 20);
  const live = new Set(researchTools({}, {}).map(t => t.name));
  const byTool = new Map();
  for (const m of SOURCE_MANIFESTS) for (const t of m.tools) {
    assert.ok(live.has(t.name), `${m.id} names ${t.name}, which is not a tool`);
    assert.ok(GROUPS.some(g => g.id === t.group), `${m.id}: no group ${t.group}`);
    if (byTool.has(t.name)) assert.equal(byTool.get(t.name), t.group, `${t.name} is in two groups across manifests`);
    byTool.set(t.name, t.group);
    assert.equal(groupOf(t.name), t.group, `${t.name} reaches its group from the manifest`);
  }
});

// The import graph of the library entry, followed through static and dynamic imports.
function graph(entry) {
  const seen = new Set(), bare = new Set(), queue = [entry];
  while (queue.length) {
    const file = queue.pop();
    if (seen.has(file)) continue;
    seen.add(file);
    const text = readFileSync(file, 'utf8');
    for (const m of text.matchAll(/(?:^|\n)\s*(?:import|export)\b[^;'"]*?\bfrom\s*['"]([^'"]+)['"]|\bimport\s*\(\s*['"]([^'"]+)['"]|(?:^|\n)\s*import\s*['"]([^'"]+)['"]/g)) {
      const spec = m[1] ?? m[2] ?? m[3];
      if (spec.startsWith('node:')) continue;
      if (spec.startsWith('.')) queue.push(resolve(dirname(file), spec)); else bare.add(spec);
    }
  }
  return { files: [...seen], bare: [...bare] };
}

test('the library entry imports only package files, Node built-ins and its two declared packages (the Claude API SDK is optional, loaded on demand)', () => {
  const { files, bare } = graph(join(CORE, 'index.mjs'));
  assert.deepEqual(files.filter(f => !f.startsWith(PKG)), [], 'nothing outside web/research/');
  assert.deepEqual(bare.sort(), ['@anthropic-ai/sdk', '@json-render/core', 'zod']);
  assert.match(readFileSync(join(PKG, 'models/providers.mjs'), 'utf8'), /loadAnthropic = \(\) => import\('@anthropic-ai\/sdk'\)/, 'the SDK is a dynamic, optional import');
});

test('footprint: exactly the declared dependencies, Node 24+, and the core stays within its byte budget', () => {
  const pkg = JSON.parse(readFileSync(join(CORE, 'package.json'), 'utf8'));
  const { bare } = graph(join(CORE, 'index.mjs'));
  assert.deepEqual(Object.keys(pkg.dependencies).sort(), bare.filter(b => b !== '@anthropic-ai/sdk').sort(), 'every runtime import is declared, and nothing more');
  assert.ok(pkg.peerDependenciesMeta['@anthropic-ai/sdk'].optional);
  assert.equal(pkg.engines.node, '>=24');
  assert.equal(pkg.exports['.'], './index.mjs');
  const { files } = graph(join(CORE, 'index.mjs'));
  const bytes = files.reduce((n, f) => n + statSync(f).size, 0);
  // Measured 2026-11-08 at about 820 KB over ~95 files. A budget, not a hope: growth past it is a decision.
  // 2026-11-19 (owner): raised from 1,000,000 to 1,020,000 for the register (series/register.mjs), which took the
  // graph from 998,947 to 1,012,534 bytes over 100 files.
  // 2026-11-22 (owner): raised to 1,030,000 when the experiment order (order-rules.mjs) and the strategy ideas
  // (ideas.mjs) met in one branch: 1,023,504 bytes over 102 files.
  // Raised 2026-11-22 by owner decision: 1,033 KB over 102 files after the Thalex, Deribit, Coinalyze and BGeometrics
  // sources, the OpenAI/xAI/Claude key providers and the larger series catalog. About 40 KB of headroom left.
  // 2026-11-23: with main's register, order rules and ideas merged in, 1,077,428 bytes over 104 files; about 22 KB left.
  assert.ok(bytes < 1_100_000, `library graph is ${bytes} bytes`);
  assert.ok(files.length < 130, `library graph has ${files.length} files`);
});

test('providers: tool results pair with the calls that asked for them, for both API shapes', () => {
  const messages = [{ role: 'system', content: 'S' }, { role: 'user', content: 'Q' }, { role: 'assistant', content: '', tool_calls: [{ function: { name: 'a', arguments: { x: 1 } } }, { function: { name: 'b', arguments: '{"y":2}' } }] },
    { role: 'tool', tool_name: 'a', content: 'ra' }, { role: 'tool', tool_name: 'b', content: 'rb' }, { role: 'system', content: 'note' }, { role: 'tool', tool_name: 'load_tools', content: 'extra' }];
  const o = toOpenAIMessages(messages);
  assert.deepEqual(o[2].tool_calls.map(c => [c.id, c.function.name, c.function.arguments]), [['call_1', 'a', '{"x":1}'], ['call_2', 'b', '{"y":2}']]);
  assert.deepEqual([o[3].tool_call_id, o[4].tool_call_id], ['call_1', 'call_2']);
  assert.equal(o[6].role, 'user', 'a result with no open call becomes a note');
  const a = toAnthropicRequest({ messages, tools: [{ type: 'function', function: { name: 'a', description: 'A', parameters: { type: 'object', properties: {} } } }] }, { model: 'claude-opus-5-5', effort: 'medium' });
  // 5-minute prompt caching: a marker on the shared prefix (tools + system) and automatic caching of the tail, no 1-hour TTL.
  assert.deepEqual(a.system, [{ type: 'text', text: 'S', cache_control: { type: 'ephemeral' } }]);
  assert.deepEqual(a.cache_control, { type: 'ephemeral' });
  assert.deepEqual(a.messages.map(m => m.role), ['user', 'assistant', 'user']);
  assert.deepEqual(a.messages[2].content.map(b => b.type), ['tool_result', 'tool_result', 'text', 'text'], 'all results of a step in one user message, later notes after them');
  assert.equal(a.messages[2].content[0].tool_use_id, a.messages[1].content[0].id);
  assert.deepEqual(a.messages[1].content[1].input, { y: 2 });
  assert.deepEqual(a.tools[0], { name: 'a', description: 'A', input_schema: { type: 'object', properties: {} } });
  assert.throws(() => fromAnthropic({ stop_reason: 'refusal', stop_details: { category: 'cyber' }, content: [] }), /declined this request \(cyber\)/);
});

test('providers: the Claude API call uses the SDK with refusal fallbacks; OpenAI-compatible and Ollama speak their wire formats; missing setup says what to do', async () => {
  const sent = [], built = [];
  class FakeAnthropic { constructor(options) { built.push(options); this.beta = { messages: { create: async body => { sent.push(body); return { stop_reason: 'tool_use', content: [{ type: 'text', text: 'Looking.' }, { type: 'tool_use', id: 't1', name: 'get_series', input: { asset: 'BTC' } }], usage: { input_tokens: 10, cache_read_input_tokens: 700, cache_creation_input_tokens: 90, output_tokens: 5 } }; } } }; } }
  const p = createProviders({ env: { ANTHROPIC_API_KEY: 'k' }, loadAnthropic: async () => ({ default: FakeAnthropic }) });
  const usage = [], reply = await p.calls.anthropic({ messages: [{ role: 'user', content: 'Q' }], tools: [] }, { onUsage: u => usage.push(u) });
  // The cost log sees the whole request with its cache split (the API's input_tokens is only the uncached part).
  assert.deepEqual(usage, [{ provider: 'anthropic', model: 'claude-opus-5-5', input_tokens: 800, cached_input_tokens: 700, cache_write_input_tokens: 90, output_tokens: 5 }]);
  assert.deepEqual(reply.tool_calls, [{ function: { name: 'get_series', arguments: { asset: 'BTC' } } }]);
  assert.deepEqual([sent[0].model, sent[0].fallbacks, sent[0].betas, sent[0].output_config.effort], ['claude-opus-5-5', 'default', ['server-side-fallback-2026-07-01'], 'medium']);
  assert.deepEqual(await p.configured('anthropic'), { ok: true });
  // A key the host supplies (a person's own, read from the secret store) reaches the client; the SDK itself only reads
  // the process environment. With no key in the settings the client is built bare, so a token or profile still resolves.
  assert.deepEqual(built, [{ apiKey: 'k' }]);
  await createProviders({ env: { ANTHROPIC_AUTH_TOKEN: 't' }, loadAnthropic: async () => ({ default: FakeAnthropic }) }).calls.anthropic({ messages: [{ role: 'user', content: 'Q' }], tools: [] });
  assert.deepEqual(built.at(-1), {});
  const missing = createProviders({ env: {}, loadAnthropic: async () => { throw Object.assign(new Error('nope'), { code: 'ERR_MODULE_NOT_FOUND' }); } });
  assert.match((await missing.configured('anthropic')).why, /npm install @anthropic-ai\/sdk/);
  const calls = [];
  const fetchImpl = async (url, init) => { calls.push([url, JSON.parse(init.body), init.headers]); return { ok: true, status: 200, json: async () => url.includes('/api/chat') ? { message: { content: '', tool_calls: [{ function: { name: 'x', arguments: { a: 1 } } }] }, prompt_eval_count: 3, eval_count: 2 } : { choices: [{ message: { content: 'Hi', tool_calls: [{ id: 'c', function: { name: 'y', arguments: '{"b":2}' } }] } }] } }; };
  const q = createProviders({ env: { RESEARCH_OPENAI_BASE_URL: 'http://llm.local/v1/', RESEARCH_OPENAI_MODEL: 'm', RESEARCH_OPENAI_API_KEY: 's', RESEARCH_OLLAMA_MODEL: 'qwen' }, fetchImpl });
  assert.deepEqual((await q.calls.openai({ messages: [{ role: 'user', content: 'Q' }], tools: [] })).tool_calls, [{ function: { name: 'y', arguments: { b: 2 } } }]);
  assert.equal(calls[0][0], 'http://llm.local/v1/chat/completions');
  assert.equal(calls[0][2].authorization, 'Bearer s');
  assert.deepEqual((await q.calls.ollama({ messages: [{ role: 'user', content: 'Q' }], tools: [] })).tool_calls, [{ function: { name: 'x', arguments: { a: 1 } } }]);
  assert.equal(calls[1][1].stream, false);
  await assert.rejects(createProviders({ env: {} }).calls.ollama({ messages: [] }), /Set RESEARCH_OLLAMA_MODEL/);
});

// OpenAI's and xAI's own APIs (2026-11-22): request and reply shapes follow their Responses API docs
// (developers.openai.com/api/docs/guides/function-calling, docs.x.ai/docs/guides/function-calling, read 2026-11-22).
test('providers: the OpenAI and xAI APIs speak the Responses API on a key, store nothing, and pair calls with results by id', async () => {
  const messages = [{ role: 'system', content: 'S' }, { role: 'user', content: 'Q' }, { role: 'assistant', content: 'Looking.', tool_calls: [{ function: { name: 'a', arguments: { x: 1 } } }] }, { role: 'tool', tool_name: 'a', content: 'ra' }];
  const tools = [{ type: 'function', function: { name: 'a', description: 'A', parameters: { type: 'object', properties: { x: { type: 'number' } } } } }];
  const r = toResponsesRequest({ messages, tools }, { model: 'm', effort: 'max' });
  assert.deepEqual(r.input, [{ role: 'system', content: 'S' }, { role: 'user', content: 'Q' }, { role: 'assistant', content: 'Looking.' },
    { type: 'function_call', call_id: 'call_1', name: 'a', arguments: '{"x":1}' }, { type: 'function_call_output', call_id: 'call_1', output: 'ra' }]);
  assert.deepEqual([r.store, r.reasoning.effort, r.tool_choice, r.tools[0].strict, r.tools[0].name], [false, 'high', 'auto', false, 'a'], 'nothing stored; max effort maps to high; strict off for schemas with optional fields');
  const sent = [], usage = [];
  const fetchImpl = async (url, init) => { sent.push([url, JSON.parse(init.body), init.headers.authorization]); return { ok: true, status: 200, json: async () => ({ status: 'completed', usage: { input_tokens: 12, output_tokens: 4 },
    output: [{ type: 'reasoning', summary: [] }, { type: 'message', role: 'assistant', content: [{ type: 'output_text', text: 'Checking.' }] }, { type: 'function_call', call_id: 'fc_1', name: 'get_series', arguments: '{"asset":"BTC"}' }] }) }; };
  const p = createProviders({ env: { OPENAI_API_KEY: 'test-openai', XAI_API_KEY: 'test-xai', RESEARCH_GROK_MODEL: 'grok-test' }, fetchImpl });
  const reply = await p.calls.gpt({ messages: [{ role: 'user', content: 'Q' }], tools }, { onUsage: u => usage.push(u) });
  assert.deepEqual([reply.content, reply.tool_calls], ['Checking.', [{ function: { name: 'get_series', arguments: { asset: 'BTC' } } }]]);
  assert.deepEqual(sent[0].slice(0, 1).concat(sent[0][1].model, sent[0][2]), ['https://api.openai.com/v1/responses', 'gpt-6.2-sol', 'Bearer test-openai']);
  assert.deepEqual(usage, [{ provider: 'gpt', input_tokens: 12, output_tokens: 4 }]);
  await p.calls.grok({ messages: [{ role: 'user', content: 'Q' }], tools: [] });
  assert.deepEqual([sent[1][0], sent[1][1].model, sent[1][2], sent[1][1].tools], ['https://api.x.ai/v1/responses', 'grok-test', 'Bearer test-xai', undefined]);
  const none = createProviders({ env: {}, fetchImpl });
  assert.deepEqual(await none.configured('grok'), { ok: false, why: 'Needs a key (XAI_API_KEY)' });
  await assert.rejects(none.calls.gpt({ messages: [] }), /OpenAI API needs a key/);
  assert.equal(sent.length, 2, 'no request goes out without a key');
  const refused = createProviders({ env: { OPENAI_API_KEY: 'k' }, fetchImpl: async () => ({ ok: true, status: 200, json: async () => ({ status: 'completed', output: [{ type: 'message', content: [{ type: 'refusal', refusal: 'No.' }] }] }) }) });
  await assert.rejects(refused.calls.gpt({ messages: [] }), /declined this request: No\./);
  const limited = createProviders({ env: { OPENAI_API_KEY: 'k' }, fetchImpl: async () => ({ ok: false, status: 429, json: async () => ({ error: { message: 'You exceeded your current quota' } }) }) });
  await assert.rejects(limited.calls.gpt({ messages: [] }), /HTTP 429: You exceeded your current quota/);
});

// input_tokens stays the whole request, as for Claude; the cached part is the provider's own count
// (Responses API usage.input_tokens_details.cached_tokens, Chat Completions usage.prompt_tokens_details.cached_tokens).
test('providers: cached input reported by the OpenAI and xAI APIs and OpenAI-compatible servers is recorded', async () => {
  const usage = [];
  const reply = { status: 'completed', output: [{ type: 'message', content: [{ type: 'output_text', text: 'ok' }] }] };
  const responsesFetch = async () => ({ ok: true, status: 200, json: async () => ({ ...reply, usage: { input_tokens: 1200, input_tokens_details: { cached_tokens: 1024 }, output_tokens: 7 } }) });
  const p = createProviders({ env: { OPENAI_API_KEY: 'k', XAI_API_KEY: 'k' }, fetchImpl: responsesFetch });
  await p.calls.gpt({ messages: [{ role: 'user', content: 'Q' }] }, { onUsage: u => usage.push(u) });
  await p.calls.grok({ messages: [{ role: 'user', content: 'Q' }] }, { onUsage: u => usage.push(u) });
  const chatFetch = async () => ({ ok: true, status: 200, json: async () => ({ choices: [{ message: { content: 'ok' } }], usage: { prompt_tokens: 900, prompt_tokens_details: { cached_tokens: 512 }, completion_tokens: 3 } }) });
  await createProviders({ env: { RESEARCH_OPENAI_BASE_URL: 'http://llm.local/v1', RESEARCH_OPENAI_MODEL: 'm' }, fetchImpl: chatFetch }).calls.openai({ messages: [{ role: 'user', content: 'Q' }] }, { onUsage: u => usage.push(u) });
  assert.deepEqual(usage, [
    { provider: 'gpt', input_tokens: 1200, cached_input_tokens: 1024, output_tokens: 7 },
    { provider: 'grok', input_tokens: 1200, cached_input_tokens: 1024, output_tokens: 7 },
    { provider: 'openai', input_tokens: 900, cached_input_tokens: 512, output_tokens: 3 }], 'the cached part of the input was dropped');
});

// Since 2026-11-18 the per-token Claude API takes a turn after a limit only where the host allows it (provider-fallback.test.mjs).
test('a local model never hands a turn to a cloud provider; the Claude API is a fallback for the subscriptions where the host allows it', async () => {
  const failing = async () => { throw new Error('You have hit your usage limit'); };
  const router = createProviderRouter({ calls: { ollama: failing, codex: async () => 'codex' } });
  await assert.rejects(router.forTurn('ollama').call({}), /usage limit/);
  const subscriptions = { codex: failing, codex2: failing, claude: failing, anthropic: async () => 'api' };
  assert.equal(await createProviderRouter({ calls: subscriptions, meteredFallback: true }).forTurn('codex').call({}), 'api');
  await assert.rejects(createProviderRouter({ calls: subscriptions }).forTurn('codex').call({}), /usage limit/);
});

test('createResearchDesk: a library caller gets the tools and runs a turn with its own model call, all state in its home', async t => {
  const home = join(temp(t), 'desk');
  const fetchImpl = async url => ({ ok: true, status: 200, json: async () => (String(url).includes('/products/') ? { price: '75000', bid: '74999', ask: '75001', time: '2026-11-08T12:00:00Z' } : {}), text: async () => '' });
  const desk = createResearchDesk({ home, fetchImpl, env: {} });
  t.after(() => desk.close());
  const names = desk.tools().map(x => x.name);
  for (const n of ['get_trades', 'get_series', 'create_watch', 'run_code', 'source_health']) assert.ok(names.includes(n), n);
  assert.equal(statSync(home).mode & 0o777, 0o700);
  let step = 0;
  const { answer, events } = await desk.ask('Show the market pulse', { modelCall: async ({ tools }) => (step++ === 0 ? { content: '', tool_calls: [{ function: { name: 'load_tools', arguments: { groups: ['desk'], why: 'state' } } }] } : step === 2 ? { content: '', tool_calls: [{ function: { name: 'desk_state', arguments: {} } }] } : { content: 'The desk holds nothing yet.', tool_calls: [] }) });
  assert.match(String(answer?.text ?? answer ?? events.findLast(e => e.type === 'answer')?.text), /holds nothing yet/);
  assert.ok(events.some(e => e.type === 'evidence' && e.data?.kind === 'desk_state'));
  await assert.rejects(desk.ask('x', {}), /needs a modelCall or a provider/);
});

test('the doctor reports the home, its stores and permissions, providers and sources, and fails on a world-readable home', async t => {
  const home = join(temp(t), 'h');
  mkdirSync(home, { mode: 0o755 });
  writeFileSync(join(home, 'x.sqlite'), '');
  const sourceCheck = async () => ({ sources: [{ source: 'kalshi', status: 'ok', ms: 120 }, { source: 'okx', status: 'failed', ms: 10, error: 'HTTP 503' }] });
  const bad = await runDoctor({ home, env: { RESEARCH_CODEX_BIN: '/nonexistent/codex', RESEARCH_CLAUDE_BIN: '/nonexistent/claude', RESEARCH_GROK_BIN: '/nonexistent/grok' }, sourceCheck });
  assert.equal(bad.ok, false);
  assert.match(bad.checks.find(c => c.name === 'Research home').fix, /chmod 700/);
  assert.equal(bad.checks.find(c => c.name === 'okx').status, 'warn');
  assert.equal(bad.checks.find(c => c.name === 'Codex').status, 'warn');
  ensureHome(home);
  const good = await runDoctor({ home, env: {}, offline: true });
  assert.equal(good.checks.find(c => c.name === 'Permission model for run_code').status, 'ok');
  assert.ok(!good.checks.some(c => c.area === 'sources'), 'offline makes no source reads');
});
