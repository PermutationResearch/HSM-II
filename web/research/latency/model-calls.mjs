// Per-call records (latency plan item 4, 2026-11-09). Phase timings say how long a turn spent on the model; these say
// which calls that time was: one record per model call, with the model, its timing and how much of its input the
// provider served from cache. The host wraps its provider call with this and feeds each record to the turn's trace
// (learning/turn-traces.mjs keeps them in `calls` and names the step or repair a call belonged to).
//
// What the timings mean:
// - ms: from the call being made to its reply, measured here. For a CLI provider that includes starting the CLI.
// - ttft_ms: to the first streamed output the caller sees. For Claude that is after any thinking; a provider that
//   does not stream delivers its whole reply at once, so this reads close to ms. null when nothing was streamed.
// - decode_ms: ms less ttft_ms, the time spent producing the reply once it had started.
// - api_ms: the provider's own count of time inside its API, when it reports one (Claude does).
// What the tokens mean: input_tokens is the whole request as the provider counted it; cached_input_tokens the part it
// read from cache; uncached_input_tokens the rest, which for Claude includes cache_write_input_tokens. Anything the
// provider did not report is null: a missing cache count is never read as zero.
// A caller may pass `labels` (the turn budget does, turn-budget.mjs): they are kept on the record, never sent to the
// provider, and never replace a measured field.
import { createHash } from 'node:crypto';
const count = v => (Number.isFinite(v) ? v : null);
// The cache question a trace must answer (2026-11-11): did this call reuse the previous call's surroundings, or did the
// harness rewrite them? `messages_prefix_shared_chars` is the common prefix with the previous call's messages in the
// same turn, closing bracket aside: when it equals that call's `messages_chars` - 1 the conversation only grew.
// `tools_sha256` says whether the offered tool list changed, which sits before the conversation in the provider prompt
// unless promptFor puts it after.
const serialized = value => { try { return JSON.stringify(value ?? null); } catch { return null; } };
const shortHash = value => { try { return createHash('sha256').update(value).digest('hex').slice(0, 16); } catch { return null; } };
const commonPrefix = (a, b) => { const n = Math.min(a.length, b.length); let i = 0; while (i < n && a.charCodeAt(i) === b.charCodeAt(i)) i += 1; return i; };
// An appended message changes the array's closing bracket, not the text before it; compare without that bracket.
const prefixOf = value => { const text = serialized(value); return text !== null && text.endsWith(']') ? text.slice(0, -1) : text; };

/** Wrap a model call `(input, options) => reply`; `record` gets one object per call, whether it succeeded or failed. */
export function meterModelCall(call, { record = () => {}, provider = () => null, now = () => performance.now() } = {}) {
  let previousPrefix = null;
  return async (input, options = {}) => {
    const { kind = null, tag = null, labels = null, ...rest } = options;
    const started = now(), from = provider();
    const messages = serialized(input?.messages), prefix = prefixOf(input?.messages), toolsHash = shortHash(serialized(input?.tools));
    const shared = prefix === null || previousPrefix === null ? null : commonPrefix(previousPrefix, prefix);
    if (prefix !== null) previousPrefix = prefix;
    let first = null, usage = null;
    const finish = error => {
      const ms = Math.round(now() - started), ttft = first === null ? null : Math.round(first - started), to = usage?.provider ?? provider() ?? from;
      const input_tokens = count(usage?.input_tokens), cached = count(usage?.cached_input_tokens);
      try {
        record({ ...labels, type: 'model_call', kind, tag, effort: rest.effort ?? null, provider: to, ...(from && to !== from ? { switched_from: from } : {}), model: usage?.model ?? null,
          ms, ttft_ms: ttft, decode_ms: ttft === null ? null : ms - ttft, api_ms: count(usage?.api_ms),
          input_tokens, cached_input_tokens: cached, uncached_input_tokens: input_tokens === null || cached === null ? null : Math.max(0, input_tokens - cached),
          cache_write_input_tokens: count(usage?.cache_write_input_tokens), output_tokens: count(usage?.output_tokens),
          messages_chars: messages === null ? null : messages.length, messages_prefix_shared_chars: shared, tools_sha256: toolsHash,
          ok: !error, ...(error ? { error: String(error?.message ?? error).slice(0, 160),
            stop_reason: error.code === 'MODEL_OUTPUT_TRUNCATED' ? 'truncated' : error.code === 'INCOMPLETE_JSON' ? 'invalid_response' : error.name === 'AbortError' ? 'cancelled' : 'error' } : {}) });
      } catch { /* a record that cannot be kept never fails the call it describes */ }
    };
    try {
      const reply = await call(input, { ...rest, onDelta: delta => { first ??= now(); rest.onDelta?.(delta); }, onUsage: u => { usage = u; rest.onUsage?.(u); } });
      if (['length', 'max_tokens', 'max_output_tokens'].includes(reply?._stop)) throw Object.assign(Error('The provider truncated its response; no unfinished answer or tool request was accepted.'), {code: 'MODEL_OUTPUT_TRUNCATED'});
      finish(null);
      return reply;
    } catch (error) { finish(error); throw error; }
  };
}
