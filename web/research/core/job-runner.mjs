// Background jobs for the research desk (2026-11-08): backfills, scheduled runs and other work that outlives one
// tool call. Each job runs in this process with an AbortSignal and reports progress; its row lives in
// <home>/jobs.sqlite so status survives a restart. A job that was running when the process stopped reads as
// interrupted, never as still running.
import { chmodSync, mkdirSync } from 'node:fs';
import { join } from 'node:path';
import { randomUUID } from 'node:crypto';
import { DatabaseSync } from 'node:sqlite';

export function createJobRunner({ home, now = () => Date.now(), maxRunning = 3 }) {
  mkdirSync(home, { recursive: true, mode: 0o700 });
  const path = join(home, 'jobs.sqlite'), db = new DatabaseSync(path);
  chmodSync(path, 0o600);
  db.exec(`CREATE TABLE IF NOT EXISTS jobs (id TEXT PRIMARY KEY, kind TEXT NOT NULL, label TEXT NOT NULL, status TEXT NOT NULL, progress TEXT, result TEXT, error TEXT,
    created_at INTEGER NOT NULL, started_at INTEGER, finished_at INTEGER)`);
  db.prepare("UPDATE jobs SET status='interrupted', finished_at=? WHERE status IN ('queued','running')").run(now());
  const live = new Map(), queue = [];
  // After close() a job that still settles has nowhere to write; its row already reads interrupted.
  let closed = false;
  const update = db.prepare('UPDATE jobs SET status=?, progress=?, result=?, error=?, started_at=COALESCE(started_at,?), finished_at=? WHERE id=?'), put = { run: (...a) => { if (!closed) update.run(...a); } };
  const row = r => r && ({ id: r.id, kind: r.kind, label: r.label, status: r.status, progress: r.progress ? JSON.parse(r.progress) : null, result: r.result ? JSON.parse(r.result) : null, error: r.error,
    created_at: Math.floor(r.created_at / 1000), started_at: r.started_at ? Math.floor(r.started_at / 1000) : null, finished_at: r.finished_at ? Math.floor(r.finished_at / 1000) : null });
  const get = id => row(db.prepare('SELECT * FROM jobs WHERE id=?').get(id));

  function pump() {
    while ([...live.values()].filter(j => j.running).length < maxRunning && queue.length) {
      const job = queue.shift();
      if (job.controller.signal.aborted) continue;
      job.running = true;
      put.run('running', null, null, null, now(), null, job.id);
      const progress = p => put.run('running', JSON.stringify(p), null, null, now(), null, job.id);
      // A job cancelled before its function starts never starts it.
      job.done = Promise.resolve().then(() => { job.controller.signal.throwIfAborted(); return job.fn({ signal: job.controller.signal, progress }); })
        .then(result => put.run(job.controller.signal.aborted ? 'cancelled' : 'done', null, JSON.stringify(result ?? null), null, now(), now(), job.id),
          error => put.run(job.controller.signal.aborted ? 'cancelled' : 'failed', null, null, String(error?.message || error).slice(0, 500), now(), now(), job.id))
        .finally(() => { live.delete(job.id); pump(); });
    }
  }

  /** Queue a job; returns its row at once. fn({signal, progress}) resolves to the job's result. */
  function start(kind, label, fn) {
    const id = randomUUID(), controller = new AbortController();
    db.prepare("INSERT INTO jobs (id, kind, label, status, created_at) VALUES (?, ?, ?, 'queued', ?)").run(id, kind, String(label).slice(0, 200), now());
    const job = { id, fn, controller, running: false, done: null };
    live.set(id, job); queue.push(job); pump();
    return get(id);
  }
  function cancel(id) {
    const job = live.get(id), current = get(id);
    if (!current) throw new Error('No such job');
    if (!job) return { ...current, note: `The job is already ${current.status}.` };
    job.controller.abort();
    if (!job.running) { put.run('cancelled', null, null, null, null, now(), id); live.delete(id); }
    return get(id);
  }
  const list = ({ kind, limit = 20 } = {}) => db.prepare(`SELECT * FROM jobs ${kind ? 'WHERE kind=?' : ''} ORDER BY created_at DESC LIMIT ?`).all(...(kind ? [kind, limit] : [limit])).map(row);
  /** Resolves when a job finishes (tests and callers that must join the work). */
  const settled = async id => { await live.get(id)?.done; return get(id); };
  const tools = () => [
    { name: 'job_status', description: 'Show one background job by id (backfills, scheduled runs): status queued, running, done, failed, cancelled or interrupted, its progress and result; without an id, list recent jobs.', inputSchema: { type: 'object', properties: { id: { type: 'string', maxLength: 64 }, kind: { type: 'string', maxLength: 40 } }, additionalProperties: false },
      handler: ({ id, kind } = {}) => { if (!id) return { kind: 'jobs', jobs: list({ kind }) }; const j = get(id); if (!j) throw new Error('No such job'); return { kind: 'jobs', jobs: [j] }; } },
    { name: 'cancel_job', description: 'Cancel a queued or running background job by id. Only when the person asks to stop it.', inputSchema: { type: 'object', properties: { id: { type: 'string', maxLength: 64 } }, required: ['id'], additionalProperties: false }, handler: ({ id }) => ({ kind: 'jobs', jobs: [cancel(id)] }) },
  ];
  function close() {
    if (closed) return;
    for (const j of live.values()) { j.controller.abort(); update.run('interrupted', null, null, null, null, now(), j.id); }
    closed = true; live.clear(); db.close();
  }
  return { start, cancel, get, list, settled, tools, close };
}
