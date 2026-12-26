// Turn traces (2026-11-08): the trajectories the improvement loop learns from. Each research turn is recorded from its
// own events: the playbook and policy versions it ran under, the groups it loaded, every tool it called and whether
// that call failed, the forward-gradable things it produced (frozen hypotheses, flow triggers), and how it ended:
// answered with verified numbers, answered but unverifiable, or failed. Turns from before tracing existed are read from
// the saved conversations, with their playbook inferred and no route (no loaded groups). State lives in <home>/traces.sqlite.
import { chmodSync, mkdirSync, readdirSync, existsSync } from 'node:fs';
import { join } from 'node:path';
import { randomUUID } from 'node:crypto';
import { DatabaseSync } from 'node:sqlite';
import { selectPlaybook } from '../core/playbooks.mjs';
import { createEvidenceStore, unpackToolRow } from '../core/evidence-store.mjs';
import { turnRemainder } from './venue-coverage.mjs';
import { TURN_STATECHART, transitionTurn, lifecycleEvent, finalTurnEvent } from './turn-lifecycle.mjs';

export const UNVERIFIED = /^I could not verify the model/;
/** A claim the check could not ground ships marked; such a turn is partial, not answered (core/claim-check.mjs). */
export const PARTIAL = /\(unverified figure\)|\(A statement was removed: its figures could not be verified/;
export const STOP_REASONS = Object.freeze(['answered', 'budget_exhausted', 'truncated', 'invalid_response', 'blocked', 'cancelled', 'error', 'unknown', 'interrupted']);
const THREAD = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}\.sqlite$/i;

/** Forward-gradable references a tool result carries: a frozen hypothesis id, flow trigger keys. */
export function refsOf(name, payload) {
  const refs = [];
  if (name === 'freeze_hypothesis' && (payload?.hypothesis?.id || payload?.id)) refs.push({ hypothesis: payload.hypothesis?.id ?? payload.id });
  for (const c of [...(payload?.crossings ?? []), ...(payload?.ideas ?? []).flatMap(i => i.evidence ?? [])]) if (typeof c?.trigger === 'string') refs.push({ trigger: c.trigger });
  return refs;
}

// Tool rows may refer to results by evidence_id (packToolRow); they read whole through the desk's evidence store,
// the one passed in or, when the home has one, opened here.
export function createTurnTraces({ home, now = () => Date.now(), code = null, evidence = null }) {
  let evidenceStore = evidence;
  const store = () => { if (!evidenceStore && existsSync(join(home, 'evidence.sqlite'))) evidenceStore = createEvidenceStore({ home, now }); return evidenceStore; };
  const rowText = text => unpackToolRow(text, store());
  mkdirSync(home, { recursive: true, mode: 0o700 });
  const path = join(home, 'traces.sqlite'), db = new DatabaseSync(path);
  chmodSync(path, 0o600);
  db.exec(`CREATE TABLE IF NOT EXISTS turn_traces (id TEXT PRIMARY KEY, thread_id TEXT, question TEXT NOT NULL, provider TEXT, started_at INTEGER NOT NULL, finished_at INTEGER,
    playbook TEXT, groups TEXT NOT NULL, tools TEXT NOT NULL, refs TEXT NOT NULL, policy TEXT NOT NULL, outcome TEXT, answer_chars INTEGER, error TEXT)`);
  // Phase timings in ms (gate, model, fetch, check, repair), added 2026-11-08 (brief §14); older stores gain the column.
  if (!db.prepare('PRAGMA table_info(turn_traces)').all().some(c => c.name === 'phases')) db.exec('ALTER TABLE turn_traces ADD COLUMN phases TEXT');
  // One record per model call (latency/model-calls.mjs), added 2026-11-09 so the model phase decomposes by call.
  if (!db.prepare('PRAGMA table_info(turn_traces)').all().some(c => c.name === 'calls')) db.exec('ALTER TABLE turn_traces ADD COLUMN calls TEXT');
  // The code that ran the turn (learning/code-version.mjs), added 2026-11-10 so a measured turn names its code.
  if (!db.prepare('PRAGMA table_info(turn_traces)').all().some(c => c.name === 'code')) db.exec('ALTER TABLE turn_traces ADD COLUMN code TEXT');
  // What the claim check removed or marked, sentence and failed figures (2026-11-11), so a partial answer is explained.
  if (!db.prepare('PRAGMA table_info(turn_traces)').all().some(c => c.name === 'dropped')) db.exec('ALTER TABLE turn_traces ADD COLUMN dropped TEXT');
  // A multi-venue question that read fewer venues than it named (2026-11-12): the typed remainder, so the turn can resume.
  if (!db.prepare('PRAGMA table_info(turn_traces)').all().some(c => c.name === 'remainder')) db.exec('ALTER TABLE turn_traces ADD COLUMN remainder TEXT');
  if (!db.prepare('PRAGMA table_info(turn_traces)').all().some(c => c.name === 'stop_reason')) db.exec('ALTER TABLE turn_traces ADD COLUMN stop_reason TEXT');
  if (!db.prepare('PRAGMA table_info(turn_traces)').all().some(c => c.name === 'lifecycle')) db.exec('ALTER TABLE turn_traces ADD COLUMN lifecycle TEXT');
  const codeJson = code ? JSON.stringify(code) : null;
  const sec = () => Math.floor(now() / 1000);

  /** Start recording one turn; feed it the turn's events, then end it with the answer or the error. */
  function begin({ id = randomUUID(), threadId = null, question, provider = null, policy = {} }) {
    const t = { id, question: String(question), reads: [], playbook: null, groups: new Set(), tools: [], refs: [], policy: { ...policy }, phases: {}, calls: [], dropped: [], pendingEvidence: [], stopReason: null, lastFailure: null, budgetSpent: false };
    t.lifecycle = {state: TURN_STATECHART.initial, history: [TURN_STATECHART.initial]};
    t.finalized = null;
    db.prepare("INSERT OR IGNORE INTO turn_traces (id, thread_id, question, provider, started_at, groups, tools, refs, policy, code) VALUES (?, ?, ?, ?, ?, '[]', '[]', '[]', ?, ?)").run(t.id, threadId, String(question).slice(0, 2000), provider, sec(), JSON.stringify(t.policy), codeJson);
    const saved=db.prepare('SELECT thread_id,question,outcome,lifecycle,finished_at FROM turn_traces WHERE id=?').get(t.id);
    if(saved.thread_id!==threadId||saved.question!==String(question).slice(0,2000))throw Error('Trace id belongs to another turn');
    if(saved.finished_at!==null){t.finalized=saved.outcome??'unknown';if(saved.lifecycle)t.lifecycle=JSON.parse(saved.lifecycle);}
    return {
      id: t.id,
      get finalState() { return t.finalized === null ? null : t.lifecycle.state; },
      observe(e) {
        if (t.finalized !== null || !e || typeof e !== 'object') return;
        const event = lifecycleEvent(e);
        if (event) {const next = transitionTurn(t.lifecycle.state, event); if (next !== t.lifecycle.state) {t.lifecycle.state = next; t.lifecycle.history.push(next);}}
        if (e.type === 'turn_stop' && STOP_REASONS.includes(e.reason)) t.stopReason = e.reason;
        if (e.type === 'answer') { t.lastFailure = null; if (STOP_REASONS.includes(e.stop_reason)) t.stopReason = e.stop_reason; }
        // A call the host could not name (the agent's own) is named by the phase that closes it: a step's model
        // phase, or the check that ran a repair. One that no phase claims (its step threw) stays unnamed.
        if (e.type === 'evidence_ref' && typeof e.evidence_id === 'string') { t.pendingEvidence.push(e.evidence_id); const read = t.reads.findLast(r => r.tool === e.name && !r.evidence_id); if (read) read.evidence_id = e.evidence_id; return; }
        if (e.type === 'model_call') { const { type, ...call } = e; if(call.call_id&&t.calls.some(c=>c.call_id===call.call_id))return; if (Number.isFinite(call.budget_ms) && call.budget_spent_ms >= call.budget_ms) t.budgetSpent = true; t.lastFailure = call.ok === false ? (STOP_REASONS.includes(call.stop_reason) ? call.stop_reason : 'error') : null; if (t.pendingEvidence.length) call.evidence_ids = [...new Set(t.pendingEvidence)]; t.pendingEvidence = []; t.calls.push(call); return; }
        if (e.type === 'phase' && (e.name === 'model' || e.name === 'check')) for (const c of t.calls) if (c.kind == null || e.name === 'model' && c.kind === 'step' && c.step == null) Object.assign(c, e.name === 'model' ? { kind: 'step', step: e.step ?? null } : { kind: 'repair' });
        if (e.type === 'phase' && e.name === 'check' && Array.isArray(e.claims?.dropped)) t.dropped.push(...e.claims.dropped.slice(0, 20));
        if (e.type === 'phase' && e.name && Number.isFinite(e.ms)) { t.phases[e.name] = (t.phases[e.name] ?? 0) + e.ms; if (Number.isFinite(e.repair_ms) && e.repair_ms > 0) t.phases.repair = (t.phases.repair ?? 0) + e.repair_ms; }
        else if (e.type === 'tool_timing' && Number.isFinite(e.data?.duration_ms ?? e.data?.duration)) t.phases.fetch = (t.phases.fetch ?? 0) + (e.data.duration_ms ?? e.data.duration);
        else if (e.type === 'playbook') t.playbook = e.id;
        else if (e.type === 'policy' && e.versions) t.policy = { ...e.versions };
        else if (e.type === 'route') for (const g of e.groups ?? []) t.groups.add(g);
        else if (e.type === 'tool_progress' && e.status === 'running' && e.tool) t.tools.push({ name: e.tool, error: false });
        else if (e.type === 'tool_progress' && ['error', 'failed'].includes(e.status) && e.tool) { const last = t.tools.findLast(x => x.name === e.tool) ?? (t.tools.push({ name: e.tool }), t.tools.at(-1)); last.error = true; if (e.error) last.error_text = String(e.error).slice(0, 160); }
        else if (e.type === 'evidence' && e.data && e.name) { t.reads.push({ tool: e.name, args: null, payload: e.data }); if (e.data.error) { const last = t.tools.findLast(x => x.name === e.name); if (last) { last.error = true; last.error_text = String(e.data.error).slice(0, 160); } } t.refs.push(...refsOf(e.name, e.data)); }
      },
      end({ answer = null, error = null, outcome: given = null, stopReason = null } = {}) {
        if (t.finalized !== null) return t.finalized;
        // One venue's series is not a pass for a question naming several: incomplete outranks answered and partial.
        const remainder = given || error || UNVERIFIED.test(String(answer ?? '')) ? null : turnRemainder({ question: t.question, reads: t.reads, evidence: store() });
        const outcome = given ?? (error ? 'error' : !answer ? 'unknown' : UNVERIFIED.test(String(answer ?? '')) ? 'unverified' : remainder ? 'incomplete' : PARTIAL.test(String(answer ?? '')) ? 'partial' : 'answered');
        const reason = STOP_REASONS.includes(stopReason) ? stopReason : error ? t.lastFailure ?? (t.stopReason === 'budget_exhausted' ? t.stopReason : 'error') : given?.startsWith('gate_') ? 'blocked' : t.budgetSpent ? 'budget_exhausted' : t.stopReason ?? (answer ? 'answered' : 'unknown');
        const state = transitionTurn(t.lifecycle.state, finalTurnEvent(reason, {answer, error})), lifecycle = {state, history: [...t.lifecycle.history, state]};
        const written = db.prepare('UPDATE turn_traces SET finished_at=?, playbook=?, groups=?, tools=?, refs=?, policy=?, outcome=?, answer_chars=?, error=?, phases=?, calls=?, dropped=?, remainder=?, stop_reason=?, lifecycle=? WHERE id=? AND finished_at IS NULL')
          .run(sec(), t.playbook, JSON.stringify([...t.groups]), JSON.stringify(t.tools), JSON.stringify(t.refs), JSON.stringify(t.policy), outcome, answer ? String(answer).length : null, error ? String(error).slice(0, 300) : null, JSON.stringify(Object.fromEntries(Object.entries(t.phases).map(([k, v]) => [k, Math.round(v)]))), JSON.stringify(t.calls), t.dropped.length ? JSON.stringify(t.dropped) : null, remainder ? JSON.stringify(remainder) : null, reason, JSON.stringify(lifecycle), t.id);
        if (written.changes) {t.finalized = outcome; t.lifecycle = lifecycle;}
        else {const saved = db.prepare('SELECT outcome,lifecycle FROM turn_traces WHERE id=?').get(t.id); t.finalized = saved?.outcome ?? 'unknown'; if (saved?.lifecycle) t.lifecycle = JSON.parse(saved.lifecycle);}
        return t.finalized;
      },
    };
  }

  const parse = r => ({ id: r.id, source: 'trace', thread_id: r.thread_id, question: r.question, at: r.started_at, playbook: r.playbook, groups: JSON.parse(r.groups), tools: JSON.parse(r.tools), refs: JSON.parse(r.refs), policy: JSON.parse(r.policy), outcome: r.outcome ?? 'interrupted', stop_reason: r.finished_at == null ? 'interrupted' : r.stop_reason ?? null, lifecycle: r.lifecycle ? JSON.parse(r.lifecycle) : null, phases: r.phases ? JSON.parse(r.phases) : null, calls: r.calls ? JSON.parse(r.calls) : null, code: r.code ? JSON.parse(r.code) : null, dropped: r.dropped ? JSON.parse(r.dropped) : [], remainder: r.remainder ? JSON.parse(r.remainder) : null });

  /** Turns saved before tracing, from the conversation stores: question, tools, outcome; playbook inferred. */
  function historical(chatsDir = join(home, 'research-chats')) {
    if (!existsSync(chatsDir)) return [];
    const out = [];
    for (const file of readdirSync(chatsDir).filter(f => THREAD.test(f))) {
      let d;
      try {
        d = new DatabaseSync(join(chatsDir, file), { readOnly: true });
        let turn = null;
        for (const row of d.prepare('SELECT i, kind, text FROM messages ORDER BY i').all()) {
          if (row.kind === 'user') { turn = { id: `${file.slice(0, -7)}:${row.i}`, source: 'conversation', thread_id: file.slice(0, -7), question: row.text, at: null, playbook: selectPlaybook(row.text)?.id ?? null, playbook_inferred: true, groups: [], tools: [], refs: [], policy: {}, outcome: 'interrupted' }; out.push(turn); }
          else if (turn && row.kind === 'tool') { try { const v = JSON.parse(rowText(row.text)); turn.tools.push({ name: v.name, error: !!v.payload?.error, ...(v.payload?.error ? { error_text: String(v.payload.error).slice(0, 160) } : {}) }); turn.refs.push(...refsOf(v.name, v.payload)); } catch { /* unreadable tool row */ } }
          else if (turn && row.kind === 'talk') turn.outcome = UNVERIFIED.test(row.text) ? 'unverified' : 'answered';
        }
      } catch { /* an unreadable conversation is skipped */ } finally { d?.close(); }
    }
    return out;
  }

  /** Every known turn, traced first; a conversation turn already traced is not counted twice. */
  function list({ limit = 2000, chatsDir } = {}) {
    const traced = db.prepare('SELECT * FROM turn_traces ORDER BY started_at DESC LIMIT ?').all(limit).map(parse);
    if (traced.length === limit) return traced;
    const seen = new Set(traced.map(t => `${t.thread_id}\u0000${t.question}`));
    return [...traced, ...historical(chatsDir).filter(t => !seen.has(`${t.thread_id}\u0000${t.question}`))].slice(0, limit);
  }
  const get = id => { const r = db.prepare('SELECT * FROM turn_traces WHERE id=?').get(id); return r ? parse(r) : null; };
  return { begin, list, get, historical, close: () => db.close() };
}
