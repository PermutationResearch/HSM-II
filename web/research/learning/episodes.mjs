// Per-asset episodic memory (2026-11-08, after SPAR's most damaging ablation). Every finished turn leaves one episode
// per asset it touched: what was asked, which tools ran, how it ended, the evidence handles its figures rest on, and a
// structured reflection: what happened, why, what to try next. At the start of a turn, the episodes of the assets the
// question names are proposed, the recall judge admits only the relevant ones, and those enter context as curated
// state rather than raw transcript. Prose is summarized freely; handles are kept whole, because a handle is one token
// and buys back the entire original. State lives in <home>/episodes.sqlite.
import { chmodSync, mkdirSync } from 'node:fs';
import { join } from 'node:path';
import { randomUUID } from 'node:crypto';
import { DatabaseSync } from 'node:sqlite';
import { typedCall, jsonIn } from './typed-call.mjs';

// No provenance, no entry: a turn that left no evidence handle leaves no episode.
// The instruction that generates reflections; a versioned policy artifact (prompt:reflection) the dreaming pass may
// revise when reflections keep failing validation, and only through a replay gate.
export const REFLECTION_PROMPT = 'Write a structured reflection on one finished research turn about an asset, for the next conversation about the same asset. Reply with JSON only: {"happened":"what was asked and found, one sentence","why":"why it came out this way (data, sources, method), one sentence","next":"what to try or check next time, one sentence"}. Write no figures or prices: the evidence handles carry them.';
const FIGURE = /[$€£]\s?\d|\d+(\.\d+)?\s?(%|bps?|k\b|m\b|bn\b)|\d+\.\d{2,}/i;

const ARG_KEYS = ['symbol', 'asset', 'coin', 'ticker', 'product', 'underlying', 'pair', 'base'];
const QUOTES = /(USDT|USDC|FDUSD|BUSD|USD|PERP|_USDC_PERP|-USD|-USDC|\/USD)$/;
const STOP = new Set(['THE', 'AND', 'FOR', 'WITH', 'WHAT', 'WHEN', 'SHOW', 'ON', 'IN', 'OF', 'TO', 'IS', 'ARE', 'VS', 'USD', 'APR', 'APY', 'CVD', 'OI', 'ETF', 'AI', 'PM', 'AM', 'UTC', 'EST', 'NOW', 'ME', 'MY', 'A', 'I']);

/** The asset an argument names, normalized: BTCUSDT, BTC-USD and btc are all BTC. */
export function entityOf(value) {
  const raw = String(value ?? '').trim().toUpperCase().replace(/[^A-Z0-9_\-/]/g, '');
  if (!raw || raw.length > 20) return null;
  const base = raw.replace(QUOTES, '').replace(/[-_/]+$/, '');
  return /^[A-Z][A-Z0-9]{1,9}$/.test(base) && !STOP.has(base) ? base : null;
}

/** The assets a turn touched, from its tool arguments (at most three). */
export function entitiesOfCalls(calls) {
  const out = [];
  for (const c of calls) for (const k of ARG_KEYS) { const e = entityOf(c.args?.[k]); if (e && !out.includes(e)) out.push(e); }
  return out.slice(0, 3);
}

export function createEpisodes({ home, now = () => Date.now(), prompt = () => REFLECTION_PROMPT }) {
  mkdirSync(home, { recursive: true, mode: 0o700 });
  const path = join(home, 'episodes.sqlite'), db = new DatabaseSync(path);
  chmodSync(path, 0o600);
  db.exec(`CREATE TABLE IF NOT EXISTS episodes (id TEXT PRIMARY KEY, entity TEXT NOT NULL, at INTEGER NOT NULL, thread_id TEXT, question TEXT NOT NULL, tools TEXT NOT NULL, outcome TEXT NOT NULL,
      handles TEXT NOT NULL, happened TEXT NOT NULL, why TEXT, next TEXT, reflected_by TEXT NOT NULL);
    CREATE INDEX IF NOT EXISTS episodes_by_entity ON episodes(entity, at);`);
  for (const col of ['answer_excerpt TEXT', 'reflection_error TEXT', 'corrected TEXT']) { try { db.exec(`ALTER TABLE episodes ADD COLUMN ${col}`); } catch { /* already there */ } }
  const sec = () => Math.floor(now() / 1000);
  const parse = r => ({ ...r, tools: JSON.parse(r.tools), handles: JSON.parse(r.handles) });

  /** The reflection for a finished turn: one low-effort model call, JSON only, no figures; a plain record if it fails. */
  async function reflect({ question, tools, outcome, answer, modelCall, instruction = prompt() }) {
    const plain = { happened: `Asked "${question.slice(0, 140)}"; ran ${tools.join(', ') || 'no tools'}; ${outcome}.`, why: null, next: null, by: 'record' };
    if (!modelCall) return plain;
    const clean = s => (typeof s === 'string' && s.trim() ? s.replace(/\s+/g, ' ').trim().slice(0, 240) : null);
    const r = await typedCall({ modelCall, retries: 1, parse: text => {
      const j = jsonIn(text);
      if (j.error) return { ok: false, error: j.error };
      const v = j.value;
      if (!clean(v?.happened) || clean(v.happened).length < 10) return { ok: false, error: 'happened must be a sentence' };
      const bad = ['happened', 'why', 'next'].find(k => FIGURE.test(String(v[k] ?? '')));
      if (bad) return { ok: false, error: `${bad} contains a figure; write none, the evidence handles carry them` };
      return { ok: true, value: { happened: clean(v.happened), why: clean(v.why), next: clean(v.next), by: 'model' } };
    }, messages: [
        { role: 'system', content: instruction },
        { role: 'user', content: `Question: ${question.slice(0, 400)}\nTools: ${tools.join(', ') || 'none'}\nOutcome: ${outcome}\nAnswer (start): ${String(answer ?? '').slice(0, 600)}` }] });
    return r.ok ? { ...r.value, attempts: r.attempts } : { ...plain, error: r.error };
  }

  /** One episode per asset the turn touched. */
  async function record({ threadId = null, question, calls = [], outcome, answer, handles = [], modelCall = null }) {
    const entities = entitiesOfCalls(calls);
    if (!entities.length || !handles.length) return [];
    const tools = [...new Set(calls.map(c => c.name))], r = await reflect({ question, tools, outcome, answer, modelCall }), at = sec();
    return entities.map(entity => {
      const id = randomUUID();
      db.prepare('INSERT INTO episodes (id, entity, at, thread_id, question, tools, outcome, handles, happened, why, next, reflected_by, answer_excerpt, reflection_error) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)')
        .run(id, entity, at, threadId, String(question).slice(0, 2000), JSON.stringify(tools), outcome, JSON.stringify([...new Set(handles)].slice(0, 12)), r.happened, r.why, r.next, r.by, String(answer ?? '').slice(0, 600), r.error ?? null);
      return id;
    });
  }

  const known = () => new Set(db.prepare('SELECT DISTINCT entity FROM episodes').all().map(r => r.entity));
  /** Assets the question names that have episodes. */
  const entitiesInQuestion = question => { const k = known(); return [...new Set(String(question).toUpperCase().match(/\b[A-Z][A-Z0-9]{1,9}\b/g) ?? [])].map(entityOf).filter(e => e && k.has(e)).slice(0, 3); };
  const forEntity = (entity, limit = 5) => db.prepare('SELECT * FROM episodes WHERE entity=? ORDER BY at DESC LIMIT ?').all(entity, limit).map(parse);

  async function judged(candidates, question, judge) {
    if (!candidates.length) return {admitted: [], why: 'no candidate episodes', status: 'empty'};
    if (typeof judge !== 'function' || typeof question !== 'string' || !question.trim()) return {admitted: [], why: 'Memory lookup requires a request-bound question and recall judge', status: 'unbound'};
    try {
      const v = await judge(question, candidates.map(e => ({question: `${e.entity}: ${e.happened}`, tool: e.tools.join('+') || 'none', args: {episode: e.id}, ran_at: new Date(e.at * 1000).toISOString()})));
      return {admitted: v.admitted.map(c => candidates.find(e => e.id === c.args.episode)).filter(Boolean), why: v.why, status: 'checked'};
    } catch (e) { return {admitted: [], why: `judge failed (${String(e.message).slice(0, 80)}): none admitted`, status: 'failed'}; }
  }

  /** Episodes for the assets the question names, admitted by the judge, as a compact context block with handles intact. */
  async function recallFor(question, { judge = null, perEntity = 5, threadId = null } = {}) {
    const candidates = entitiesInQuestion(question).flatMap(e => forEntity(e, perEntity)).filter(e => e.thread_id !== threadId);
    if (!candidates.length) return { text: null, admitted: [], proposed: 0 };
    const {admitted, why} = await judged(candidates, question, judge);
    if (!admitted.length) return { text: null, admitted: [], proposed: candidates.length, why };
    const lines = admitted.map(e => `- ${e.entity} ${new Date(e.at * 1000).toISOString().slice(0, 10)}: ${e.happened}${e.why ? ` Why: ${e.why}` : ''}${e.next ? ` Next: ${e.next}` : ''}${e.handles.length ? ` Evidence: ${e.handles.join(', ')}` : ''} (${e.outcome})`);
    return { text: `Asset memory from earlier conversations (admitted by the recall judge; zoom_evidence any handle for its figures):\n${lines.join('\n')}`, admitted: admitted.map(e => e.id), proposed: candidates.length, why };
  }

  const tools = ({question, threadId = null, judge = null} = {}) => [{ name: 'asset_memory', description: 'Show what earlier conversations found about one asset: each episode\'s question, tools, outcome, the evidence handles its figures rest on, and its reflection (what happened, why, what to try next).',
    inputSchema: { type: 'object', properties: { entity: { type: 'string', maxLength: 20 }, limit: { type: 'integer', minimum: 1, maximum: 20 } }, required: ['entity'], additionalProperties: false }, annotations: { readOnlyHint: true },
    handler: async ({ entity, limit = 8 }) => {
      const e = entityOf(entity); if (!e) throw new Error('entity must be an asset symbol like BTC or NVDA');
      const candidates = db.prepare('SELECT * FROM episodes WHERE entity=? AND (? IS NULL OR thread_id IS NULL OR thread_id<>?) ORDER BY at DESC LIMIT ?').all(e, threadId, threadId, limit).map(parse);
      const result = await judged(candidates, question, judge);
      return {kind: 'asset_memory', entity: e, episodes: result.admitted,
        ...(['unbound', 'failed'].includes(result.status) ? {error: result.why} : {}),
        gate: {status: result.status, proposed: candidates.length, admitted: result.admitted.length, why: result.why},
        note: 'Episodes are curated state from finished turns; figures live behind the evidence handles.'};
    } }];
  /** The latest episodes, newest first. */
  const recent = (limit = 50) => db.prepare('SELECT * FROM episodes ORDER BY at DESC LIMIT ?').all(limit).map(parse);
  /** Correct an episode against the record (its outcome, its handles), keeping what was changed and why. */
  function correct(id, { outcome, handles } = {}, why = 'checked against the record') {
    const e = db.prepare('SELECT * FROM episodes WHERE id=?').get(id);
    if (!e) throw new Error('No such episode');
    const changes = { ...(outcome !== undefined ? { outcome: [e.outcome, outcome] } : {}), ...(handles !== undefined ? { handles: [JSON.parse(e.handles), handles] } : {}) };
    db.prepare('UPDATE episodes SET outcome=?, handles=?, corrected=? WHERE id=?').run(outcome ?? e.outcome, JSON.stringify(handles ?? JSON.parse(e.handles)), JSON.stringify({ why, changes, at: sec() }), id);
    return parse(db.prepare('SELECT * FROM episodes WHERE id=?').get(id));
  }
  return { record, recallFor, forEntity, entitiesInQuestion, recent, correct, reflect, tools, close: () => db.close() };
}
