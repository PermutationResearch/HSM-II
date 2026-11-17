// Claim-level grounding (brief §14): a failing sentence gets one repair, then only its failing clause is removed.
import { hasNumericClaim, numeralsIn } from './numeric-grounding.mjs';

export const UNVERIFIED_MARK = '(unverified figure)';
export const REMOVED_NOTE = '(A statement was removed: its figures could not be verified against the tool results.)';
/** An answer that shipped with a claim removed or marked. */
export const PARTIAL_ANSWER = /\(unverified figure\)|\(A statement was removed: its figures could not be verified/;
export const REPAIR_PROMPT = 'Rewrite one sentence of a research answer so every number in it is a numeric_references token copied verbatim from the list (like {{value:c}}). Keep its meaning, units and caveats; never type digits or spelled numbers, and do no arithmetic; a token carries its own sign, so put no -, + or dash next to it. If no token fits a number, describe it without the number. Reply with the rewritten sentence only.';

// Lines stay lines; a sentence ends at . ! or ? then a space and a capital, backtick, bold or link (not after a
// list number, vs., e.g. or an initial). A removal never leaves an odd **.
const SENTENCE_END = /(?<!^\s*(?:\*\*)?\d+\.|\b(?:vs|e\.g|i\.e|etc|Inc|St|U\.S|[A-Z])\.)(?<=[.!?])(\s+)(?=[A-Z`*[(])/;
const segmentsOf = text => text.split(/(\n+)/).flatMap(part => /^\n+$/.test(part) ? [part] : part.split(SENTENCE_END));
const isGap = s => !s || /^\s+$/.test(s);

/** The reference a typed figure stands for: exactly one reference matches at its shown precision, else null. */
// A typed percent matches a percent field, or a fraction field at 100x.
function referenceFor(figure, references, text = '') {
  const target = figure.value * figure.scale, tolerance = 0.5 * 10 ** -figure.decimals * figure.scale * (1 + 1e-9), near = v => Math.abs(v - target) <= tolerance || (!figure.signed && Math.abs(-v - target) <= tolerance);
  const matches = references.filter(r => !figure.percent ? near(r.value) : /pct|percent/i.test(r.path) ? near(r.value) : /(rate|share|probability|apy|utilization|annualized)$/i.test(r.path) && near(r.value * 100));
  // Several fields hold it (a strike in chain and legs): take the one the sentence names, else the latest.
  if (matches.length < 2) return matches[0] ?? null;
  const words = new Set(String(text).toLowerCase().match(/[a-z]+/g)), named = matches.filter(r => r.path.toLowerCase().split(/[^a-z]+/).some(w => w.length > 3 && words.has(w)));
  return (named.length ? named : matches).at(-1);
}

const allowed = (figure, allow) => allow?.some(a => a.value === figure.value);
const typedFigures = (text, allow) => numeralsIn(text).filter(f => !allowed(f, allow) && !(f.scale === 1 && !f.percent && !f.unit && f.decimals === 0 && Math.abs(f.value) <= 10));
const verified = (text, refs, allow) => !hasNumericClaim(text, { allow }) && refs.resolve(text) !== null;

/** Swap each typed figure that matches a reference for its token ("$" kept outside the token). */
function mechanical(text, list, allow) {
  let out = text, swapped = 0;
  for (const figure of typedFigures(text, allow)) {
    const ref = referenceFor(figure, list, text);
    if (!ref || !out.includes(figure.text)) continue;
    out = out.replace(figure.text, `${figure.text.startsWith('$') ? '$' : ''}${ref.token}`);
    swapped++;
  }
  return { text: out, swapped };
}

/** Remove the figures that could not be checked and say so; a sentence still stating a number (spelled, or with a
 * misused reference) is removed whole. Tokens that are fine resolve. */
// Clause-level degrade: keep resolving clauses, drop only the failing one; a lone failing clause keeps the removal note.
const CLAUSE = /(,\s+|;\s*|:\s+|\s+—\s+)/;
function degrade(text, refs, allow) {
  const trailing = text.match(/\s+$/)?.[0] ?? '', parts = text.split(CLAUSE), kept = [];
  let afterDrop = false;
  for (let i = 0; i < parts.length; i += 2) {
    const body = parts[i], sep = parts[i + 1] ?? '';
    if (!body.trim()) continue;
    const figures = typedFigures(body, allow);
    if (figures.length && parts.length > 2) { afterDrop = true; continue; }
    let marked = body;
    for (const figure of figures) marked = marked.replace(figure.text, UNVERIFIED_MARK);
    const stripped = marked.replaceAll(UNVERIFIED_MARK, ' ');
    if (hasNumericClaim(stripped, { allow }) || refs.resolve(stripped) === null) { afterDrop = true; continue; }
    if (afterDrop && /^(?:e\.g\.|i\.e\.|and\b|but\b|or\b|nor\b|yet\b|so\b|which\b|while\b|whereas\b|though\b|although\b)/i.test(body.trim())) continue;
    afterDrop = false;
    kept.push({ text: refs.resolve(marked), sep });
  }
  if (!kept.length) return REMOVED_NOTE + trailing;
  return kept.map((part, i) => part.text + (i < kept.length - 1 ? (part.sep || ', ') : '')).join('').trimEnd() + trailing;
}

/**
 * Check a draft claim by claim. `refs` is the turn's createNumericReferences(); `repair(prompt, { signal })` returns one
 * rewritten sentence (or null): once per failing sentence, the first `maxRepairs` only, in parallel. At `deadlineMs`
 * finished repairs are kept and the signal aborts the rest.
 */
// exempt: sentences kept as written (figures read off a pasted image).
export async function checkClaims(draft, { refs, allow = [], repair = null, deadlineMs = 25_000, maxRepairs = 8, signal = null, exempt = null, now = () => Date.now() }) {
  const started = now(), stats = { sentences: 0, failing: 0, mechanical: 0, repaired: 0, unverified: 0, repair_ms: 0 };
  // A trailing run of bare citations says nothing (2026-11-11): dropped.
  draft = String(draft).replace(/([.!?])\s+(?:\{\{value:[a-z]+\}\}[\s,]*(?:and|or|vs\.?)?\s*)+\.?\s*$/, '$1');
  // A dash between two references is a range, unless a result follows (a formula, checked in grounded-numbers); a
  // minus before a negative value repeats its sign.
  const neg = new Set(refs.list().filter(r => r.value < 0).map(r => r.token));
  draft = draft.replace(/\}\}\s*[-–]\s*\{\{(?!value:[a-z]+\}\}%?\s*=)/g, '}} to {{').replace(/[-−]\s*(\{\{value:[a-z]+\}\})/g, (m, t) => neg.has(t) ? t : m);
  if (verified(draft, refs, allow)) return { text: refs.resolve(draft), stats: { ...stats, check_ms: now() - started } };
  const list = refs.list(), segments = segmentsOf(draft), out = [...segments], pending = [];
  segments.forEach((segment, i) => {
    if (isGap(segment)) return;
    stats.sentences++;
    if (verified(segment, refs, allow)) { out[i] = refs.resolve(segment); return; }
    if (exempt?.test(segment)) { out[i] = refs.resolveLoose(segment); return; }
    stats.failing++;
    const fixed = mechanical(segment, list, allow);
    if (fixed.swapped && verified(fixed.text, refs, allow)) { stats.mechanical++; out[i] = refs.resolve(fixed.text); return; }
    pending.push({ i, text: fixed.text });
  });
  if (pending.length && repair) {
    const repairStarted = now(), table = list.slice(0, 160).map(r => `${r.token} = ${r.value} (${r.tool}: ${r.path})`).join('\n'), stop = new AbortController(), replies = [];
    let timer;
    const deadline = new Promise(resolve => { timer = setTimeout(resolve, deadlineMs); timer.unref?.(); });
    const attempts = Promise.all(pending.slice(0, maxRepairs).map((p, k) => Promise.resolve().then(() => repair(`${REPAIR_PROMPT}\n\nReferences:\n${table}\n\nSentence:\n${p.text}`, { signal: stop.signal })).then(reply => { replies[k] = reply; }, () => {})));
    await Promise.race([attempts, deadline]);
    clearTimeout(timer);
    stop.abort();
    stats.repair_ms = now() - repairStarted;
    replies.forEach((reply, k) => {
      const text = typeof reply === 'string' ? reply.trim() : '';
      if (text && verified(text, refs, allow)) { const p = pending[k]; out[p.i] = refs.resolve(text) + (/\s$/.test(segments[p.i]) ? segments[p.i].match(/\s+$/)[0] : ''); p.done = true; stats.repaired++; }
    });
  }
  signal?.throwIfAborted?.();
  for (const p of pending) if (!p.done) { out[p.i] = degrade(p.text, refs, allow); stats.unverified++; (stats.dropped ??= []).push({ text: p.text.slice(0, 240), figures: typedFigures(p.text, allow).map(f => f.text) }); }
  return { text: out.join('').replace(/^.*$/gm, l => (stats.unverified && !(l.split('**').length % 2) ? l.replaceAll('**', '') : l)), stats: { ...stats, check_ms: now() - started } };
}
