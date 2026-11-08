// Judge-gated recall (2026-11-08). Keyword search over earlier conversations proposes candidates; before any of them
// enters the model's context, one small low-effort model call admits only those that bear on the current question.
// Ungated recall is noise injected exactly when context is most precious. The judge sees short descriptions (question,
// tool, arguments), never the stored results, and answers with indices; anything it cannot parse admits nothing.
export const JUDGE_MAX_CANDIDATES = 30;

export function judgePrompt(question, candidates) {
  const list = candidates.slice(0, JUDGE_MAX_CANDIDATES).map((c, i) => `[${i}] ${c.ran_at ? String(c.ran_at).slice(0, 10) : ''} asked: "${String(c.question ?? '').slice(0, 160)}" → ${c.tool} ${JSON.stringify(c.args ?? {}).slice(0, 120)}`).join('\n');
  return [{ role: 'system', content: 'You decide which earlier research runs are relevant to a new question. Admit a run only if its result would help answer the new question (same asset, market or study, and still meaningful now). Reply with JSON only: {"admit":[indices],"why":"one line"}. Admit none when none fit.' },
    { role: 'user', content: `New question: "${String(question).slice(0, 400)}"\nEarlier runs:\n${list}` }];
}

/** Indices the judge admitted, or null when its reply is not the expected JSON. */
export function parseVerdict(text, count) {
  const match = /\{[\s\S]*\}/.exec(String(text ?? ''));
  if (!match) return null;
  try {
    const v = JSON.parse(match[0]);
    if (!Array.isArray(v.admit)) return null;
    return { admit: [...new Set(v.admit.filter(i => Number.isInteger(i) && i >= 0 && i < count))], why: typeof v.why === 'string' ? v.why.slice(0, 200) : null };
  } catch { return null; }
}

/** A judge from any research model call: (question, candidates) → {admitted, why, judged}. With `log`, every verdict
 * is recorded (judge-data.mjs) so the owner can label it and a small local judge can be trained and gated on the labels. */
export function createRecallJudge(modelCall, { log = null, judge: judgeLabel = null } = {}) {
  return async function judge(question, candidates) {
    const shown = candidates.slice(0, JUDGE_MAX_CANDIDATES);
    if (!shown.length) return { admitted: [], why: 'no candidates', judged: false };
    const reply = await modelCall({ messages: judgePrompt(question, shown), tools: [] }, { effort: 'low' });
    const verdict = parseVerdict(reply?.content, shown.length);
    if (!verdict) throw new Error('the recall judge gave no usable verdict');
    try { log?.({ question, candidates: shown, admitted: verdict.admit, why: verdict.why, judge: typeof judgeLabel === 'function' ? judgeLabel() : judgeLabel }); } catch { /* logging never blocks recall */ }
    return { admitted: verdict.admit.map(i => shown[i]), why: verdict.why, judged: true };
  };
}
