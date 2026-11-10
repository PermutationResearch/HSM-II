// Answer feedback (2026-11-08): structured dissatisfaction as loop fuel. Every answer can be voted up or down; a down
// vote must say briefly what went wrong. Votes are stored with the turn they judge, the improvement loop reads a down
// vote as an attributed failure with its reason (richer and cheaper than inferring one), and reports count every vote
// as human input. State lives in <home>/feedback.sqlite.
import { chmodSync, mkdirSync } from 'node:fs';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';

export function createFeedback({ home, traces, now = () => Date.now() }) {
  mkdirSync(home, { recursive: true, mode: 0o700 });
  const path = join(home, 'feedback.sqlite'), db = new DatabaseSync(path);
  chmodSync(path, 0o600);
  db.exec('CREATE TABLE IF NOT EXISTS answer_feedback (trace_id TEXT PRIMARY KEY, at INTEGER NOT NULL, vote TEXT NOT NULL CHECK(vote IN (\'up\',\'down\')), reason TEXT, question TEXT)');

  /** One vote per turn (a later vote replaces it); a down vote needs a reason. */
  function record({ trace_id, vote, reason = '' }) {
    const t = traces.get(String(trace_id ?? ''));
    if (!t) throw new Error('No such turn');
    if (!['up', 'down'].includes(vote)) throw new Error('vote is up or down');
    const why = String(reason ?? '').replace(/\s+/g, ' ').trim();
    if (vote === 'down' && (why.length < 3 || why.length > 300)) throw new Error('say briefly what went wrong (3–300 characters)');
    db.prepare('INSERT INTO answer_feedback (trace_id, at, vote, reason, question) VALUES (?, ?, ?, ?, ?) ON CONFLICT(trace_id) DO UPDATE SET at=excluded.at, vote=excluded.vote, reason=excluded.reason')
      .run(t.id, Math.floor(now() / 1000), vote, why || null, t.question.slice(0, 500));
    return { trace_id: t.id, vote, reason: why || null };
  }
  const forTraces = () => new Map(db.prepare('SELECT trace_id, vote, reason FROM answer_feedback').all().map(r => [r.trace_id, { vote: r.vote, reason: r.reason }]));
  const counts = () => db.prepare("SELECT COUNT(*) total, SUM(vote='up') up, SUM(vote='down') down FROM answer_feedback").get();
  const recent = (limit = 20) => db.prepare('SELECT * FROM answer_feedback ORDER BY at DESC LIMIT ?').all(limit);
  return { record, forTraces, counts, recent, close: () => db.close() };
}
