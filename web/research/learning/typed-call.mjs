// Typed extraction (2026-11-08, after RLM): when the loop asks a model for structure (a policy candidate, a
// reflection), the reply is parsed and validated in code, and a failure is sent back with the exact error for a bounded
// number of retries. The model never certifies its own extraction; what fails validation never enters a store.
/** @param {(text: string) => {ok: boolean, value?: any, error?: string}} parse */
export async function typedCall({ modelCall, messages, parse, retries = 1, effort = 'low' }) {
  let msgs = messages, last = 'no reply';
  for (let i = 0; i <= retries; i++) {
    let text = '';
    try { text = String((await modelCall({ tools: [], messages: msgs }, { effort }))?.content ?? ''); }
    catch (e) { return { ok: false, error: `model call failed: ${String(e.message || e).slice(0, 160)}`, attempts: i + 1 }; }
    const r = parse(text);
    if (r.ok) return { ok: true, value: r.value, attempts: i + 1 };
    last = r.error;
    msgs = [...msgs, { role: 'assistant', content: text.slice(0, 2000) }, { role: 'system', content: `That reply failed validation: ${r.error}. Reply again with JSON only, fixing exactly that.` }];
  }
  return { ok: false, error: last, attempts: retries + 1 };
}

/** The first JSON object in a reply, or an error saying there was none. */
export function jsonIn(text) {
  const m = /\{[\s\S]*\}/.exec(String(text ?? ''));
  if (!m) return { error: 'no JSON object in the reply' };
  try { return { value: JSON.parse(m[0]) }; } catch (e) { return { error: `invalid JSON (${String(e.message).slice(0, 80)})` }; }
}
