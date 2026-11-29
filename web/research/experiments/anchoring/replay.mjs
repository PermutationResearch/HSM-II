import { createHash } from 'node:crypto';

export const hash = value => createHash('sha256').update(typeof value === 'string' ? value : JSON.stringify(value)).digest('hex');
const references = text => new Set(String(text).match(/\bev_[0-9a-f]{16}\b/g) ?? []);
const allText = rows => rows.map(row => row.text).join('\n');

// Conservative review signal, not a semantic leakage proof. Normalize the common
// digit/unit paraphrases; unsupported worded quantities still need human review.
export function numericValues(text) {
  const clean = String(text).normalize('NFKC').replace(/ev_[0-9a-f]{16}|\b0x[\da-f]+\b/gi, ' ');
  const values = new Set();
  for (const match of clean.matchAll(/(?<![\w.])([-+−]?\d[\d,]*(?:\.\d+)?)(?:\s*(%|percent\b|per cent\b|bps\b|basis points?\b|[kmb]\b))?/gi)) {
    let value = Number(match[1].replaceAll(',', '').replace('−', '-'));
    const unit = (match[2] ?? '').toLowerCase();
    if (unit === '%' || /percent|per cent/.test(unit)) value /= 100;
    else if (/bps|basis/.test(unit)) value /= 10_000;
    else value *= ({ k: 1e3, m: 1e6, b: 1e9 }[unit] ?? 1);
    if (Number.isFinite(value)) values.add(Number(value.toPrecision(12)).toString());
  }
  return values;
}

export function prepareReplay(rows, questionId) {
  if (!Array.isArray(rows) || rows.some((r, i) => !Number.isSafeInteger(r.i) || typeof r.text !== 'string' || (i && r.i <= rows[i - 1].i))) {
    throw Error('Saved message ids must be unique and increasing, with text');
  }
  const q = rows.findIndex(row => row.i === questionId);
  if (q < 1 || rows[q].kind !== 'user') throw Error('Follow-up must name a saved user message with a parent');
  if (rows[q - 1].kind !== 'talk') throw Error('Parent boundary is ambiguous: the previous row must be the answer');
  const next = rows.findIndex((r, i) => i > q && r.kind === 'user');
  const end = next < 0 ? rows.length : next;
  const prefix = rows.slice(0, q), excluded = rows.slice(q, end), suffix = rows.slice(end);
  const knownRefs = references(allText(prefix));
  for (const id of references(allText(excluded))) {
    if (!knownRefs.has(id) && references(allText(suffix)).has(id)) throw Error('Later history depends on excluded evidence');
  }
  const originalAnswers = excluded.filter(r => r.kind === 'talk').map(r => r.text.trim()).filter(Boolean);
  if (originalAnswers.some(answer => suffix.some(r => r.text.includes(answer)))) throw Error('Later history repeats the excluded answer');
  const knownNumbers = numericValues(allText(prefix) + '\n' + rows[q].text);
  const answerNumbers = numericValues(originalAnswers.join('\n'));
  const laterNumbers = numericValues(allText(suffix));
  const numeric_overlap = [...answerNumbers].filter(n => !knownNumbers.has(n) && laterNumbers.has(n));
  const project = source => source.map((r, i) => ({ i, source_message_id: r.i, kind: r.kind, text: r.text }));
  const anchored = project(prefix), appended = project([...prefix, ...suffix]);
  return {
    question: rows[q].text, question_message_id: questionId, anchor_message_id: prefix.at(-1).i,
    contexts: { anchored, appended }, excluded_followup_message_ids: excluded.map(r => r.i),
    frozen_followup_tool_rows: excluded.filter(r => r.kind === 'tool'),
    source_log_sha256: hash(rows), source_prefix_sha256: hash(prefix),
    arms_identical: hash(anchored) === hash(appended), suffix_user_turns: suffix.filter(r => r.kind === 'user').length,
    leak_review: { numeric_overlap, status: numeric_overlap.length ? 'needs_owner_review' : 'no_automatic_flag', semantic_review_required: true },
  };
}

export function verifyEvidence(records) {
  if (!Array.isArray(records)) throw Error('Frozen evidence is required');
  const seen = new Set();
  for (const record of records) {
    const digest = hash(record.tool + '\n' + record.args + '\n' + record.body);
    if (record.sha256 !== digest || record.id !== 'ev_' + digest.slice(0, 16) || seen.has(record.id)) throw Error('Evidence identity/hash mismatch');
    JSON.parse(record.args); JSON.parse(record.body); seen.add(record.id);
  }
  return seen;
}

export function freezeEvidence(replay, resolveEvidence) {
  const rows = [...replay.contexts.appended, ...replay.frozen_followup_tool_rows];
  const records = new Map(), pending = new Set();
  for (const row of rows) {
    for (const id of references(row.text)) pending.add(id);
    if (row.kind !== 'tool') continue;
    let tool;
    try { tool = JSON.parse(row.text); } catch { throw Error('Saved tool row is not JSON'); }
    if (tool.payload === undefined) continue;
    const args = JSON.stringify(tool.args ?? {}), body = JSON.stringify(tool.payload);
    const sha256 = hash(tool.name + '\n' + args + '\n' + body), id = 'ev_' + sha256.slice(0, 16);
    records.set(id, { id, tool: tool.name, args, body, sha256 });
    for (const ref of references(body)) pending.add(ref);
  }
  for (const id of pending) {
    const record = resolveEvidence(id) ?? records.get(id);
    if (!record) throw Error('Missing frozen evidence: ' + id);
    const normalized = { ...record, sha256: hash(record.tool + '\n' + record.args + '\n' + record.body) };
    verifyEvidence([normalized]); records.set(id, normalized);
    for (const ref of references(record.body)) pending.add(ref);
  }
  const frozen = [...records.values()]; verifyEvidence(frozen); return frozen;
}

// Deliberate allowlist: grading criteria, exclusions and original answers never
// reach the answerer. Evidence is accessible only through this frozen tool seam.
export function answerInput(fixture, arm) {
  if (!['anchored', 'appended'].includes(arm)) throw Error('Unknown arm');
  return { question: fixture.question, history: fixture.contexts[arm].map(({ i, kind, text }) => ({ i, kind, text })) };
}
