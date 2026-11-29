// Model providers (2026-11-08): one call contract for every model the research chat can think with. A call takes
// {messages, tools} (the agent's chat-style messages and function tools) and returns {role:'assistant', content,
// tool_calls:[{function:{name, arguments}}]}. Codex and the Claude CLI keep their own adapters (streaming-models.mjs,
// subscription logins); this module adds three more:
//   anthropic  the Claude API through the official SDK (@anthropic-ai/sdk), loaded only if it is installed, so the
//              research core keeps no dependency. Model RESEARCH_ANTHROPIC_MODEL (default claude-opus-5-5).
//   openai     any OpenAI-compatible chat-completions server: RESEARCH_OPENAI_BASE_URL, RESEARCH_OPENAI_MODEL, and
//              RESEARCH_OPENAI_API_KEY when the server needs one.
//   ollama     a local Ollama: RESEARCH_OLLAMA_MODEL, RESEARCH_OLLAMA_URL (default http://127.0.0.1:11434).
// The agent's messages name a tool result by tool_name, not by call id; the converters give each requested call an id
// and pair results with calls in order, so every API sees results tied to the calls that asked for them.

export const PROVIDER_INFO = Object.freeze({
  codex: { label: 'Codex', kind: 'subscription' }, codex2: { label: 'Codex (second account)', kind: 'subscription' }, claude: { label: 'Claude', kind: 'subscription' },
  anthropic: { label: 'Claude API', kind: 'api' }, openai: { label: 'OpenAI-compatible', kind: 'api' }, ollama: { label: 'Ollama (local)', kind: 'local' },
});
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
  return { model, max_tokens: 16000, output_config: { effort }, ...(system.length ? { system: system.join('\n\n') } : {}), messages: turns,
    ...(tools?.length ? { tools: tools.map(t => ({ name: t.function.name, description: t.function.description || '', input_schema: t.function.parameters || { type: 'object', properties: {} } })) } : {}) };
}

export function fromAnthropic(response) {
  if (response.stop_reason === 'refusal') throw new Error(`Claude declined this request${response.stop_details?.category ? ` (${response.stop_details.category})` : ''}`);
  const text = response.content.filter(b => b.type === 'text').map(b => b.text).join('');
  return { role: 'assistant', content: text, tool_calls: response.content.filter(b => b.type === 'tool_use').map(b => ({ function: { name: b.name, arguments: b.input ?? {} } })) };
}
const fromChatMessage = m => ({ role: 'assistant', content: m?.content || '', tool_calls: (m?.tool_calls || []).map(c => ({ function: { name: c.function?.name, arguments: parseArgs(c.function?.arguments) } })) });

export function createProviders({ env = process.env, fetchImpl = fetch, loadAnthropic = () => import('@anthropic-ai/sdk') } = {}) {
  let sdk = null, sdkError = null;
  async function anthropicClient() {
    if (sdk) return sdk;
    try { const mod = await loadAnthropic(); const Anthropic = mod.default ?? mod.Anthropic; sdk = new Anthropic(); return sdk; }
    catch (e) { sdkError = e; throw new Error('The Claude API provider needs @anthropic-ai/sdk installed beside the research desk (npm install @anthropic-ai/sdk); it is not bundled'); }
  }
  const effortFor = options => (['low', 'medium', 'high', 'xhigh', 'max'].includes(options?.effort) ? options.effort : 'medium');

  const calls = {
    async anthropic(input, options = {}) {
      if (input.image) throw new Error('Image attachments require the Codex provider');
      const client = await anthropicClient();
      const body = toAnthropicRequest(input, { model: env.RESEARCH_ANTHROPIC_MODEL || 'claude-opus-5-5', effort: effortFor(options) });
      // Server-side refusal fallback ("default" routing): a declined turn re-runs on the model Anthropic picks for that
      // category instead of stopping. Set RESEARCH_ANTHROPIC_FALLBACKS=0 to turn it off.
      const fallback = env.RESEARCH_ANTHROPIC_FALLBACKS === '0' ? {} : { betas: ['server-side-fallback-2026-07-01'], fallbacks: 'default' };
      const response = await client.beta.messages.create({ ...body, ...fallback }, { signal: options.signal });
      if (response.usage) options.onUsage?.({ provider: 'anthropic', input_tokens: response.usage.input_tokens, output_tokens: response.usage.output_tokens });
      const reply = fromAnthropic(response);
      if (reply.content) options.onDelta?.(reply.content);
      return reply;
    },
    async openai(input, options = {}) {
      if (input.image) throw new Error('Image attachments require the Codex provider');
      const base = String(env.RESEARCH_OPENAI_BASE_URL || '').replace(/\/$/, '');
      if (!base || !env.RESEARCH_OPENAI_MODEL) throw new Error('Set RESEARCH_OPENAI_BASE_URL and RESEARCH_OPENAI_MODEL for the OpenAI-compatible provider');
      const response = await fetchImpl(`${base}/chat/completions`, { method: 'POST', signal: options.signal, headers: { 'content-type': 'application/json', ...(env.RESEARCH_OPENAI_API_KEY ? { authorization: `Bearer ${env.RESEARCH_OPENAI_API_KEY}` } : {}) },
        body: JSON.stringify({ model: env.RESEARCH_OPENAI_MODEL, messages: toOpenAIMessages(input.messages), ...(input.tools?.length ? { tools: input.tools, tool_choice: 'auto' } : {}) }) });
      const body = await response.json().catch(() => ({}));
      if (!response.ok) throw new Error(`OpenAI-compatible server returned HTTP ${response.status}: ${String(body.error?.message || '').slice(0, 200)}`);
      if (body.usage) options.onUsage?.({ provider: 'openai', input_tokens: body.usage.prompt_tokens, output_tokens: body.usage.completion_tokens });
      const reply = fromChatMessage(body.choices?.[0]?.message);
      if (reply.content) options.onDelta?.(reply.content);
      return reply;
    },
    async ollama(input, options = {}) {
      if (input.image) throw new Error('Image attachments require the Codex provider');
      if (!env.RESEARCH_OLLAMA_MODEL) throw new Error('Set RESEARCH_OLLAMA_MODEL for the Ollama provider');
      const base = String(env.RESEARCH_OLLAMA_URL || 'http://127.0.0.1:11434').replace(/\/$/, '');
      const messages = toOpenAIMessages(input.messages).map(m => (m.tool_calls ? { ...m, tool_calls: m.tool_calls.map(c => ({ function: { name: c.function.name, arguments: parseArgs(c.function.arguments) } })) } : m));
      let response;
      try { response = await fetchImpl(`${base}/api/chat`, { method: 'POST', signal: options.signal, headers: { 'content-type': 'application/json' }, body: JSON.stringify({ model: env.RESEARCH_OLLAMA_MODEL, messages, tools: input.tools || [], stream: false }) }); }
      catch (e) { throw new Error(`Ollama is not answering at ${base} (${e.cause?.code || e.message})`); }
      const body = await response.json().catch(() => ({}));
      if (!response.ok) throw new Error(`Ollama returned HTTP ${response.status}: ${String(body.error || '').slice(0, 200)}`);
      options.onUsage?.({ provider: 'ollama', input_tokens: body.prompt_eval_count, output_tokens: body.eval_count });
      const reply = fromChatMessage(body.message);
      if (reply.content) options.onDelta?.(reply.content);
      return reply;
    },
  };

  /** Whether a provider is set up enough to offer; `why` says what is missing. Network is not touched. */
  async function configured(name) {
    if (name === 'anthropic') {
      try { await anthropicClient(); } catch (e) { return { ok: false, why: e.message }; }
      return env.ANTHROPIC_API_KEY || env.ANTHROPIC_AUTH_TOKEN || env.ANTHROPIC_PROFILE || env.RESEARCH_ANTHROPIC_ENABLE === '1' ? { ok: true } : { ok: false, why: 'No Anthropic credential in the environment (ANTHROPIC_API_KEY, ANTHROPIC_AUTH_TOKEN or ANTHROPIC_PROFILE; RESEARCH_ANTHROPIC_ENABLE=1 when an `ant auth login` profile is the default)' };
    }
    if (name === 'openai') return env.RESEARCH_OPENAI_BASE_URL && env.RESEARCH_OPENAI_MODEL ? { ok: true } : { ok: false, why: 'Set RESEARCH_OPENAI_BASE_URL and RESEARCH_OPENAI_MODEL' };
    if (name === 'ollama') return env.RESEARCH_OLLAMA_MODEL ? { ok: true } : { ok: false, why: 'Set RESEARCH_OLLAMA_MODEL (and RESEARCH_OLLAMA_URL if not on 127.0.0.1:11434)' };
    return { ok: false, why: 'not an API provider' };
  }
  return { calls, configured, info: PROVIDER_INFO, sdkError: () => sdkError };
}
