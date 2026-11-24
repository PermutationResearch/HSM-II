// Model providers (2026-11-08): one call contract for every model the research chat can think with. A call takes
// {messages, tools} (the agent's chat-style messages and function tools) and returns {role:'assistant', content,
// tool_calls:[{function:{name, arguments}}]}. Codex and the Claude CLI keep their own adapters (streaming-models.mjs,
// subscription logins); this module adds the others:
//   anthropic  the Claude API (POST /v1/messages) on a person's key, ANTHROPIC_API_KEY; model RESEARCH_ANTHROPIC_MODEL
//              (default claude-opus-5-5). Plain fetch since 2026-11-23: the optional @anthropic-ai/sdk it loaded before
//              was installed on no desk, the live release included, so a saved Claude key could never answer.
//   openai     any OpenAI-compatible chat-completions server: RESEARCH_OPENAI_BASE_URL, RESEARCH_OPENAI_MODEL, and
//              RESEARCH_OPENAI_API_KEY when the server needs one.
//   ollama     a local Ollama: RESEARCH_OLLAMA_MODEL, RESEARCH_OLLAMA_URL (default http://127.0.0.1:11434).
//   gpt, grok  OpenAI's and xAI's own APIs on a person's key (owner, 2026-11-22: bring your own key, or we host). Both
//              speak the Responses API (POST /v1/responses), because on 2026-11-22 OpenAI's docs said its current
//              flagships call tools only there and xAI's called Chat Completions its legacy endpoint. Keys
//              OPENAI_API_KEY / XAI_API_KEY; model RESEARCH_GPT_MODEL / RESEARCH_GROK_MODEL, defaults read from their
//              model pages that day. `store: false`, so neither provider keeps the conversation.
// RESEARCH_ANTHROPIC_BASE_URL, RESEARCH_GPT_BASE_URL and RESEARCH_GROK_BASE_URL point a key provider at another address
// (tests use a stand-in server). A refused key gets a fixed message, never the provider's text, which can quote the key.
// Moved out of core/ on 2026-11-22 so core stays under its byte ceiling; core imports it.
// The agent's messages name a tool result by tool_name, not by call id; the converters give each requested call an id
// and pair results with calls in order, so every API sees results tied to the calls that asked for them.

export const PROVIDER_INFO = Object.freeze({
  codex: { label: 'Codex', kind: 'subscription' }, codex2: { label: 'Codex (second account)', kind: 'subscription' }, claude: { label: 'Claude', kind: 'subscription' }, 'grok-cli': { label: 'Grok', kind: 'subscription' },
  anthropic: { label: 'Claude API', kind: 'api', base: 'https://api.anthropic.com/v1', baseEnv: 'RESEARCH_ANTHROPIC_BASE_URL', keyEnv: 'ANTHROPIC_API_KEY', modelEnv: 'RESEARCH_ANTHROPIC_MODEL', model: 'claude-opus-5-5' },
  openai: { label: 'OpenAI-compatible', kind: 'api' },
  gpt: { label: 'OpenAI API', kind: 'api', base: 'https://api.openai.com/v1', baseEnv: 'RESEARCH_GPT_BASE_URL', keyEnv: 'OPENAI_API_KEY', modelEnv: 'RESEARCH_GPT_MODEL', model: 'gpt-6.2-sol' },
  grok: { label: 'xAI API (Grok)', kind: 'api', base: 'https://api.x.ai/v1', baseEnv: 'RESEARCH_GROK_BASE_URL', keyEnv: 'XAI_API_KEY', modelEnv: 'RESEARCH_GROK_MODEL', model: 'grok-4.7' },
  ollama: { label: 'Ollama (local)', kind: 'local' },
});
/** The providers a host offers once their settings are present: every one that is not a subscription login. */
export const API_PROVIDERS = Object.freeze(Object.keys(PROVIDER_INFO).filter(name => PROVIDER_INFO[name].kind !== 'subscription'));
// Responses API reasoning effort tops out at high on both providers' docs (2026-11-22).
const REASONING = Object.freeze({ low: 'low', medium: 'medium', high: 'high', xhigh: 'high', max: 'high' });
const json = v => (typeof v === 'string' ? v : JSON.stringify(v ?? {}));
const parseArgs = v => { if (v && typeof v === 'object') return v; try { const o = JSON.parse(v || '{}'); return o && typeof o === 'object' && !Array.isArray(o) ? o : {}; } catch { return {}; } };

/** Chat-completions messages with call ids; a result with no open call becomes a user note. */
export function toOpenAIMessages(messages) {
  const out = [], open = [];
  let n = 0;
  for (const m of messages) {
    if (m.role === 'assistant') {
      const calls = (m.tool_calls || []).map(c => ({ id: `call_${++n}`, type: 'function', function: { name: c.function?.name ?? c.name, arguments: json(c.function?.arguments ?? c.arguments) } }));
      open.push(...calls.map(c => c.id));
      out.push({ role: 'assistant', content: m.content || '', ...(calls.length ? { tool_calls: calls } : {}) });
    } else if (m.role === 'tool') {
      const id = open.shift();
      out.push(id ? { role: 'tool', tool_call_id: id, content: String(m.content ?? '') } : { role: 'user', content: `Result of ${m.tool_name || 'a tool'}: ${m.content}` });
    } else out.push({ role: m.role === 'system' ? 'system' : 'user', content: String(m.content ?? '') });
  }
  return out;
}

/** A Messages API request body: leading system messages become `system`, later ones operator notes in the user turn. */
export function toAnthropicRequest({ messages, tools }, { model, effort }) {
  const system = [], turns = [], open = [];
  let n = 0, started = false;
  const push = (role, block) => { const last = turns.at(-1); if (last?.role === role) last.content.push(block); else turns.push({ role, content: [block] }); };
  for (const m of messages) {
    if (m.role === 'system' && !started) { system.push(String(m.content ?? '')); continue; }
    started = true;
    if (m.role === 'assistant') {
      if (m.content) push('assistant', { type: 'text', text: m.content });
      for (const c of m.tool_calls || []) { const id = `toolu_${String(++n).padStart(4, '0')}`; open.push(id); push('assistant', { type: 'tool_use', id, name: c.function?.name ?? c.name, input: parseArgs(c.function?.arguments ?? c.arguments) }); }
    } else if (m.role === 'tool') {
      const id = open.shift();
      push('user', id ? { type: 'tool_result', tool_use_id: id, content: String(m.content ?? '') } : { type: 'text', text: `Result of ${m.tool_name || 'a tool'}: ${m.content}` });
    } else push('user', { type: 'text', text: m.role === 'system' ? `Operator note: ${m.content}` : String(m.content ?? '') });
  }
  if (turns[0]?.role !== 'user') turns.unshift({ role: 'user', content: [{ type: 'text', text: '(conversation continues)' }] });
  // Prompt caching on the 5-minute TTL (no `ttl`: writes cost 1.25x input, against 2x for 1 hour; a turn's calls come
  // seconds apart). One marker ends the shared tools + system prefix; the top-level field caches the growing tail.
  return { model, max_tokens: 16000, output_config: { effort }, cache_control: { type: 'ephemeral' },
    ...(system.length ? { system: [{ type: 'text', text: system.join('\n\n'), cache_control: { type: 'ephemeral' } }] } : {}), messages: turns,
    ...(tools?.length ? { tools: tools.map(t => ({ name: t.function.name, description: t.function.description || '', input_schema: t.function.parameters || { type: 'object', properties: {} } })) } : {}) };
}

export function fromAnthropic(response) {
  if (response.stop_reason === 'refusal') throw new Error(`Claude declined this request${response.stop_details?.category ? ` (${response.stop_details.category})` : ''}`);
  const text = response.content.filter(b => b.type === 'text').map(b => b.text).join('');
  return { role: 'assistant', content: text, tool_calls: response.content.filter(b => b.type === 'tool_use').map(b => ({ function: { name: b.name, arguments: b.input ?? {} } })), ...(response.stop_reason ? {_stop: response.stop_reason} : {}) };
}
/** A Responses API request: the chat messages as input items, calls and results paired by call id, nothing stored. */
export function toResponsesRequest({ messages, tools }, { model, effort }) {
  const input = toOpenAIMessages(messages).flatMap(m => (m.role === 'assistant'
    ? [...(m.content ? [{ role: 'assistant', content: m.content }] : []), ...(m.tool_calls || []).map(c => ({ type: 'function_call', call_id: c.id, name: c.function.name, arguments: c.function.arguments }))]
    : m.role === 'tool' ? [{ type: 'function_call_output', call_id: m.tool_call_id, output: m.content }] : [{ role: m.role, content: m.content }]));
  // strict is off because the desk's tool schemas do not list every property as required, which strict mode demands.
  return { model, input, store: false, reasoning: { effort: REASONING[effort] ?? 'medium' },
    ...(tools?.length ? { tools: tools.map(t => ({ type: 'function', name: t.function.name, description: t.function.description || '', parameters: t.function.parameters || { type: 'object', properties: {} }, strict: false })), tool_choice: 'auto' } : {}) };
}

export function fromResponses(body) {
  const out = Array.isArray(body?.output) ? body.output : [], parts = out.filter(o => o?.type === 'message').flatMap(o => (Array.isArray(o.content) ? o.content : []));
  const text = parts.filter(c => c.type === 'output_text').map(c => c.text).join(''), refusal = parts.find(c => c.type === 'refusal');
  if (!text && refusal) throw new Error(`The model declined this request: ${String(refusal.refusal ?? '').slice(0, 200)}`);
  const stop = body?.status === 'incomplete' ? body.incomplete_details?.reason || 'incomplete' : null;
  return { role: 'assistant', content: text, tool_calls: out.filter(o => o?.type === 'function_call').map(o => ({ function: { name: o.name, arguments: parseArgs(o.arguments) } })), ...(stop ? { _stop: stop } : {}) };
}
// Key-shaped text (the key itself, sk-…/xai-… tokens, masked ones like sk-…****abcd) is cut from provider error text.
const scrub = (text, key) => String(text).split(key).join('[key]').replace(/\S*\*{3,}\S*|\b(?:sk|xai)-\S+/g, '[key]');
// OpenAI-style usage counts the whole input and names the cached part in a details object; an absent count is left out.
const cachedPart = details => (Number.isFinite(details?.cached_tokens) ? { cached_input_tokens: details.cached_tokens } : {});
const fromChatMessage = (m, stop) => ({ role: 'assistant', content: m?.content || '', tool_calls: (m?.tool_calls || []).map(c => ({ function: { name: c.function?.name, arguments: parseArgs(c.function?.arguments) } })), ...(stop ? {_stop: stop} : {}) });

// creditsGateway (2026-11-23): a hosted desk reaches every provider through the gateway's model proxy, which answers 402
// when the account's Research Chat credits run out; that is said plainly, with no provider name. A turn's id, when
// given, rides as x-research-turn so the gateway can group the turn's charges.
export function createProviders({ env = process.env, fetchImpl = fetch, creditsGateway = false } = {}) {
  const effortFor = options => (['low', 'medium', 'high', 'xhigh', 'max'].includes(options?.effort) ? options.effort : 'medium');

  /** One POST to a key provider's API; `auth(key)` gives its auth headers. Returns the parsed body of a 2xx reply. */
  async function post(name, path, auth, body, { signal, turnId } = {}) {
    const p = PROVIDER_INFO[name], key = env[p.keyEnv];
    if (!key) throw new Error(`${p.label} needs a key: save one under API keys, or set ${p.keyEnv}`);
    const turn = typeof turnId === 'string' && /^[\w.:-]{1,100}$/.test(turnId) ? { 'x-research-turn': turnId } : {};
    const response = await fetchImpl(`${String(env[p.baseEnv] || p.base).replace(/\/+$/, '')}${path}`, { method: 'POST', signal, headers: { 'content-type': 'application/json', ...turn, ...auth(key) }, body: JSON.stringify(body) });
    const data = await response.json().catch(() => ({}));
    if (creditsGateway && response.status === 402) throw new Error('Out of Research Chat credits: top up to keep researching.');
    if (response.status === 401) throw new Error(`${p.label} refused the key (HTTP 401): check it under API keys, or in ${p.keyEnv}`);
    if (!response.ok) throw new Error(`${p.label} returned HTTP ${response.status}: ${scrub(typeof data.error === 'string' ? data.error : data.error?.message || '', key).slice(0, 200)}`);
    return data;
  }

  async function responses(name, input, options = {}) {
    const p = PROVIDER_INFO[name];
    const body = await post(name, '/responses', key => ({ authorization: `Bearer ${key}` }), toResponsesRequest(input, { model: env[p.modelEnv] || p.model, effort: effortFor(options) }), options);
    if (body.usage) options.onUsage?.({ provider: name, input_tokens: body.usage.input_tokens, ...cachedPart(body.usage.input_tokens_details), output_tokens: body.usage.output_tokens });
    const reply = fromResponses(body);
    if (reply.content) options.onDelta?.(reply.content);
    return reply;
  }

  const calls = {
    async anthropic(input, options = {}) {
      const body = toAnthropicRequest(input, { model: env.RESEARCH_ANTHROPIC_MODEL || PROVIDER_INFO.anthropic.model, effort: effortFor(options) });
      // Server-side refusal fallback ("default" routing): a declined turn re-runs on the model Anthropic picks for that
      // category instead of stopping. Set RESEARCH_ANTHROPIC_FALLBACKS=0 to turn it off.
      const fallback = env.RESEARCH_ANTHROPIC_FALLBACKS !== '0';
      const response = await post('anthropic', '/messages', key => ({ 'x-api-key': key, 'anthropic-version': '2026-10-21', ...(fallback ? { 'anthropic-beta': 'server-side-fallback-2026-07-01' } : {}) }), fallback ? { ...body, fallbacks: 'default' } : body, options);
      const u = response.usage, read = u?.cache_read_input_tokens ?? 0, wrote = u?.cache_creation_input_tokens ?? 0;
      // input_tokens counts only the uncached part; the record's input is the whole request, as for the Claude app.
      if (u) options.onUsage?.({ provider: 'anthropic', model: response.model ?? body.model, input_tokens: u.input_tokens + read + wrote, cached_input_tokens: read, cache_write_input_tokens: wrote, output_tokens: u.output_tokens });
      const reply = fromAnthropic(response);
      if (reply.content) options.onDelta?.(reply.content);
      return reply;
    },
    async openai(input, options = {}) {
      const base = String(env.RESEARCH_OPENAI_BASE_URL || '').replace(/\/$/, '');
      if (!base || !env.RESEARCH_OPENAI_MODEL) throw new Error('Set RESEARCH_OPENAI_BASE_URL and RESEARCH_OPENAI_MODEL for the OpenAI-compatible provider');
      const response = await fetchImpl(`${base}/chat/completions`, { method: 'POST', signal: options.signal, headers: { 'content-type': 'application/json', ...(env.RESEARCH_OPENAI_API_KEY ? { authorization: `Bearer ${env.RESEARCH_OPENAI_API_KEY}` } : {}) },
        body: JSON.stringify({ model: env.RESEARCH_OPENAI_MODEL, messages: toOpenAIMessages(input.messages), ...(input.tools?.length ? { tools: input.tools, tool_choice: 'auto' } : {}) }) });
      const body = await response.json().catch(() => ({}));
      if (!response.ok) throw new Error(`OpenAI-compatible server returned HTTP ${response.status}: ${String(body.error?.message || '').slice(0, 200)}`);
      if (body.usage) options.onUsage?.({ provider: 'openai', input_tokens: body.usage.prompt_tokens, ...cachedPart(body.usage.prompt_tokens_details), output_tokens: body.usage.completion_tokens });
      const reply = fromChatMessage(body.choices?.[0]?.message, body.choices?.[0]?.finish_reason);
      if (reply.content) options.onDelta?.(reply.content);
      return reply;
    },
    gpt: (input, options) => responses('gpt', input, options),
    grok: (input, options) => responses('grok', input, options),
    async ollama(input, options = {}) {
      if (!env.RESEARCH_OLLAMA_MODEL) throw new Error('Set RESEARCH_OLLAMA_MODEL for the Ollama provider');
      const base = String(env.RESEARCH_OLLAMA_URL || 'http://127.0.0.1:11434').replace(/\/$/, '');
      const messages = toOpenAIMessages(input.messages).map(m => (m.tool_calls ? { ...m, tool_calls: m.tool_calls.map(c => ({ function: { name: c.function.name, arguments: parseArgs(c.function.arguments) } })) } : m));
      let response;
      try { response = await fetchImpl(`${base}/api/chat`, { method: 'POST', signal: options.signal, headers: { 'content-type': 'application/json' }, body: JSON.stringify({ model: env.RESEARCH_OLLAMA_MODEL, messages, tools: input.tools || [], stream: false }) }); }
      catch (e) { throw new Error(`Ollama is not answering at ${base} (${e.cause?.code || e.message})`); }
      const body = await response.json().catch(() => ({}));
      if (!response.ok) throw new Error(`Ollama returned HTTP ${response.status}: ${String(body.error || '').slice(0, 200)}`);
      options.onUsage?.({ provider: 'ollama', input_tokens: body.prompt_eval_count, output_tokens: body.eval_count });
      const reply = fromChatMessage(body.message, body.done_reason);
      if (reply.content) options.onDelta?.(reply.content);
      return reply;
    },
  };

  /** Whether a provider is set up enough to offer; `why` says what is missing. Network is not touched. */
  async function configured(name) {
    if (name === 'openai') return env.RESEARCH_OPENAI_BASE_URL && env.RESEARCH_OPENAI_MODEL ? { ok: true } : { ok: false, why: 'Set RESEARCH_OPENAI_BASE_URL and RESEARCH_OPENAI_MODEL' };
    if (PROVIDER_INFO[name]?.base) return env[PROVIDER_INFO[name].keyEnv] ? { ok: true } : { ok: false, why: `Needs a key (${PROVIDER_INFO[name].keyEnv})` };
    if (name === 'ollama') return env.RESEARCH_OLLAMA_MODEL ? { ok: true } : { ok: false, why: 'Set RESEARCH_OLLAMA_MODEL (and RESEARCH_OLLAMA_URL if not on 127.0.0.1:11434)' };
    return { ok: false, why: 'not an API provider' };
  }
  return { calls, configured, info: PROVIDER_INFO };
}
