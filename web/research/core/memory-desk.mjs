// Desk memory (2026-11-08): recall past tool runs across saved conversations (each conversation is a SQLite file in
// <home>/research-chats, read here read-only), pin one run's result as frozen evidence in <home>/pins.sqlite, and
// desk_state: what the desk holds right now (series, jobs, watches, alerts, ideas, hypotheses, pins, cards), for the
// chat header and for the model.
import { chmodSync, existsSync, mkdirSync, readdirSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { createHash, randomUUID } from 'node:crypto';
import { DatabaseSync } from 'node:sqlite';
import { schema } from './lifecycle.mjs';
import { createEvidenceStore, unpackToolRow } from './evidence-store.mjs';

const THREAD = /^[0-9a-f-]{36}\.sqlite$/;

// Tool rows may refer to results by evidence_id (packToolRow); they read whole through the desk's evidence store,
// the one passed in or, when the home has one, opened here.
export function createMemoryDesk({ home, summaries = () => ({}), now = () => Date.now(), maxThreads = 200, evidence = null }) {
  let evidenceStore = evidence;
  const rowText = text => { if (!evidenceStore && existsSync(join(home, 'evidence.sqlite'))) evidenceStore = createEvidenceStore({ home, now }); return unpackToolRow(text, evidenceStore); };
  mkdirSync(home, { recursive: true, mode: 0o700 });
  const chats = join(home, 'research-chats'), path = join(home, 'pins.sqlite'), db = new DatabaseSync(path);
  chmodSync(path, 0o600);
  db.exec(`CREATE TABLE IF NOT EXISTS pins (id TEXT PRIMARY KEY, thread_id TEXT NOT NULL, message INTEGER NOT NULL, tool TEXT NOT NULL, args TEXT NOT NULL, payload TEXT NOT NULL, sha256 TEXT NOT NULL,
      title TEXT NOT NULL, note TEXT, question TEXT, ran_at TEXT, pinned_at INTEGER NOT NULL, hidden INTEGER NOT NULL DEFAULT 0);
    CREATE TRIGGER IF NOT EXISTS pins_frozen BEFORE UPDATE OF payload, sha256, tool, args ON pins BEGIN SELECT RAISE(ABORT, 'pinned evidence is frozen'); END;`);
  const sec = () => Math.floor(now() / 1000);
  const threads = () => (existsSync(chats) ? readdirSync(chats).filter(f => THREAD.test(f)).map(f => ({ f, at: statSync(join(chats, f)).mtimeMs })).sort((a, b) => b.at - a.at).slice(0, maxThreads) : []);
  function open(file) { return new DatabaseSync(join(chats, file), { readOnly: true }); }

  /** Tool runs whose question, tool name or arguments match every query word, newest first. */
  function recallRuns({ query = '', tool, days = 90, limit = 20 } = {}) {
    const words = String(query).toLowerCase().split(/\s+/).filter(w => w.length > 1), since = new Date(now() - Math.min(Math.max(days, 1), 3650) * 86400_000).toISOString(), out = [];
    for (const { f } of threads()) {
      let db2;
      try {
        db2 = open(f);
        const rows = db2.prepare("SELECT i, kind, text, date FROM messages WHERE kind IN ('user','tool') AND date >= ? ORDER BY i").all(since);
        let question = null;
        for (const r of rows) {
          if (r.kind === 'user') { question = r.text.slice(0, 300); continue; }
          let run; try { run = JSON.parse(rowText(r.text)); } catch { continue; }
          if (tool && run.name !== tool) continue;
          const hay = `${question ?? ''} ${run.name} ${JSON.stringify(run.args ?? {})}`.toLowerCase();
          if (!words.every(w => hay.includes(w))) continue;
          const p = run.payload, summary = p && typeof p === 'object' ? { kind: p.kind ?? p.schema ?? null, symbol: p.symbol ?? p.coin ?? p.asset ?? p.ticker ?? null, error: p.error ?? null } : null;
          out.push({ thread_id: f.slice(0, -7), message: r.i, ran_at: r.date, question, tool: run.name, args: run.args ?? {}, result: summary });
        }
      } catch { /* an unreadable or older conversation file is skipped */ } finally { db2?.close(); }
    }
    out.sort((a, b) => String(b.ran_at).localeCompare(String(a.ran_at)));
    return { kind: 'recalled_runs', query, tool: tool ?? null, searched_threads: threads().length, runs: out.slice(0, Math.min(Math.max(limit, 1), 100)), total: out.length,
      note: 'Past tool runs from saved conversations, as they were returned then; re-run a tool for current data. pin_evidence freezes one by thread_id and message.' };
  }

  function pinEvidence({ thread_id, message, title, note } = {}) {
    const file = `${String(thread_id ?? '')}.sqlite`;
    if (!THREAD.test(file) || !existsSync(join(chats, file))) throw new Error('No saved conversation with that thread_id; recall_runs gives thread_id and message');
    let db2, row, question = null;
    try {
      db2 = open(file);
      row = db2.prepare("SELECT i, text, date FROM messages WHERE i=? AND kind='tool'").get(Number(message));
      question = db2.prepare("SELECT text FROM messages WHERE kind='user' AND i<? ORDER BY i DESC LIMIT 1").get(Number(message))?.text?.slice(0, 300) ?? null;
    } finally { db2?.close(); }
    if (!row) throw new Error('That message is not a tool run');
    const run = JSON.parse(rowText(row.text)), payload = JSON.stringify(run.payload ?? null), id = randomUUID(), sha256 = createHash('sha256').update(payload).digest('hex');
    db.prepare('INSERT INTO pins (id, thread_id, message, tool, args, payload, sha256, title, note, question, ran_at, pinned_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)')
      .run(id, thread_id, row.i, run.name, JSON.stringify(run.args ?? {}), payload, sha256, String(title || `${run.name} ${row.date.slice(0, 10)}`).slice(0, 120), note ? String(note).slice(0, 500) : null, question, row.date, sec());
    return { kind: 'pin', pin: { id, title: String(title || `${run.name} ${row.date.slice(0, 10)}`).slice(0, 120), tool: run.name, args: run.args ?? {}, ran_at: row.date, sha256, bytes: payload.length, note: note ?? null },
      note: 'The result is frozen as it was returned (with its SHA-256); it does not refresh.' };
  }
  const listPins = () => ({ kind: 'pins', pins: db.prepare('SELECT id, title, tool, args, ran_at, pinned_at, note, sha256 FROM pins WHERE hidden=0 ORDER BY pinned_at DESC LIMIT 100').all().map(p => ({ ...p, args: JSON.parse(p.args) })) });
  function readPin({ id } = {}) {
    const p = db.prepare('SELECT * FROM pins WHERE id=?').get(String(id ?? ''));
    if (!p) throw new Error('No such pin');
    const intact = createHash('sha256').update(p.payload).digest('hex') === p.sha256;
    return { kind: 'pinned_evidence', id: p.id, title: p.title, tool: p.tool, args: JSON.parse(p.args), ran_at: p.ran_at, question: p.question, note: p.note, intact, payload: JSON.parse(p.payload) };
  }
  function unpin({ id } = {}) { const r = db.prepare('UPDATE pins SET hidden=1 WHERE id=?').run(String(id ?? '')); if (!r.changes) throw new Error('No such pin'); return listPins(); }

  function deskState() {
    return { kind: 'desk_state', observed_at: sec(), ...summaries(), pins: db.prepare('SELECT COUNT(*) n FROM pins WHERE hidden=0').get().n, conversations: threads().length,
      note: 'What this desk holds now; each count has its own list tool (series_status, job_status, list_watches, alert_history, list_ideas, list_hypotheses, list_pins, list_cards).' };
  }

  // Judge gate: keyword search proposes, the judge disposes. Without a judge (or when it fails) only the top keyword
  // hits pass, and the result says the gate did not run.
  async function gatedRecall(args = {}, { question, judge } = {}) {
    const found = recallRuns({ ...args, limit: 100 }), limit = Math.min(Math.max(args.limit ?? 10, 1), 30);
    if (!judge || !question || !found.runs.length) return { ...found, runs: found.runs.slice(0, Math.min(limit, 5)), gate: { judged: false, candidates: found.runs.length, admitted: Math.min(found.runs.length, limit, 5), why: judge ? 'nothing to judge' : 'no judge on this desk: top keyword matches only' } };
    try {
      const v = await judge(question, found.runs);
      return { ...found, runs: v.admitted.slice(0, limit), gate: { judged: true, candidates: Math.min(found.runs.length, 30), admitted: v.admitted.length, why: v.why } };
    } catch (e) {
      return { ...found, runs: found.runs.slice(0, Math.min(limit, 5)), gate: { judged: false, candidates: found.runs.length, admitted: Math.min(found.runs.length, 5), why: `judge failed (${String(e.message).slice(0, 120)}): top keyword matches only` } };
    }
  }
  const tools = ({ question, judge } = {}) => [
    { name: 'recall_runs', description: 'Find earlier tool runs in saved conversations by words in the question, tool name or arguments (and optionally one tool), newest first, with thread_id and message to pin one. A relevance judge admits only runs that bear on this question; the result says how many were proposed and admitted.', inputSchema: schema({ query: { type: 'string', maxLength: 120 }, tool: { type: 'string', maxLength: 64 }, days: { type: 'integer', minimum: 1, maximum: 3650 }, limit: { type: 'integer', minimum: 1, maximum: 100 } }), handler: args => gatedRecall(args, { question, judge }) },
    { name: 'pin_evidence', description: 'Pin one earlier tool run (thread_id and message from recall_runs) as frozen evidence with a title and note. Only when the person asks to keep or pin something.', inputSchema: schema({ thread_id: { type: 'string', maxLength: 40 }, message: { type: 'integer', minimum: 1 }, title: { type: 'string', maxLength: 120 }, note: { type: 'string', maxLength: 500 } }, ['thread_id', 'message']), handler: pinEvidence },
    { name: 'list_pins', description: 'List pinned evidence.', inputSchema: schema({}), handler: listPins },
    { name: 'read_pin', description: 'Read one pinned result in full, with a check that it is unchanged since pinning.', inputSchema: schema({ id: { type: 'string', maxLength: 64 } }, ['id']), handler: readPin },
    { name: 'unpin', description: 'Hide a pin from the list (the frozen record is kept). Only when asked.', inputSchema: schema({ id: { type: 'string', maxLength: 64 } }, ['id']), handler: unpin },
    { name: 'desk_state', description: 'What this desk holds right now: stored series, running jobs, active watches and unseen alerts, open ideas, hypotheses, pins, cards and dashboards.', inputSchema: schema({}), handler: deskState },
  ];
  return { tools, recallRuns, gatedRecall, pinEvidence, listPins, readPin, deskState, close: () => db.close() };
}
