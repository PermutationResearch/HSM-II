// Async tasks (brief §15 steps 1–2, 2026-11-09): work that outlives the turn that started it. A source read that runs
// past its deadline (source-calls.mjs) is detached into a task instead of being dropped: the turn continues and says
// the task's id, the read keeps running, and its result is stored when it lands, so task_result returns it later
// without asking the source again. The host composes this, as it does source-calls; core runs without it.
//
// - Tasks live in <home>/async-tasks.sqlite (0600): tool, arguments, status, timings, and the result payload.
// - Statuses: running, done, failed (the read returned an error), lost (the workspace stopped before it landed; a
//   restart marks every running task lost, never done). A task is never re-run on its own.
// - A stored result is capped at MAX_RESULT_BYTES; a larger one is kept as done with no payload, saying so.
// - settled(id) is the awaitable completion seam for tests and callers.
import { chmodSync, mkdirSync } from 'node:fs';
import { join } from 'node:path';
import { randomBytes } from 'node:crypto';
import { DatabaseSync } from 'node:sqlite';

// 4 MB: a live check on 2026-11-09 found three Polymarket events at 704 KB, over the first 512 KB cap.
export const MAX_RESULT_BYTES = 4_000_000, LIST_LIMIT = 20;
const ID = /^task_[0-9a-f]{12}$/;

export function createAsyncTasks({ home, now = () => Date.now(), maxResultBytes = MAX_RESULT_BYTES }) {
  mkdirSync(home, { recursive: true, mode: 0o700 });
  const path = join(home, 'async-tasks.sqlite'), db = new DatabaseSync(path);
  chmodSync(path, 0o600);
  db.exec(`CREATE TABLE IF NOT EXISTS tasks (id TEXT PRIMARY KEY, kind TEXT NOT NULL, tool TEXT NOT NULL, args TEXT NOT NULL, status TEXT NOT NULL,
    started_at INTEGER NOT NULL, detached_at INTEGER NOT NULL, finished_at INTEGER, ms INTEGER, result TEXT, error TEXT, note TEXT)`);
  db.prepare("UPDATE tasks SET status='lost', note='the workspace stopped before the read finished' WHERE status='running'").run();
  const pending = new Map();
  let closed = false;
  const finish = db.prepare('UPDATE tasks SET status=?, finished_at=?, ms=?, result=?, error=?, note=? WHERE id=? AND status=\'running\'');
  const row = id => db.prepare('SELECT * FROM tasks WHERE id=?').get(String(id ?? ''));
  const view = (r, withResult = false) => r && { id: r.id, kind: r.kind, tool: r.tool, args: JSON.parse(r.args), status: r.status, started_at: r.started_at, detached_at: r.detached_at,
    finished_at: r.finished_at, ms: r.ms, ...(r.error ? { error: r.error } : {}), ...(r.note ? { note: r.note } : {}), ...(withResult && r.result ? { result: JSON.parse(r.result) } : {}) };

  /** What a stored task keeps of a tool response: its structured payload, else its text, else the error message. */
  function outcomeOf(response) {
    const r = response?.result, message = response?.error?.message ?? (r?.isError ? r.content?.find(c => c.type === 'text')?.text ?? 'the tool returned an error' : null);
    if (message) return { error: String(message).slice(0, 600) };
    const payload = r?.structuredContent ?? (r?.content?.length ? { kind: 'text', text: r.content.filter(c => c.type === 'text').map(c => c.text).join('\n') } : null);
    return { payload };
  }

  /**
   * Detach an in-flight read. `promise` is the read itself; it is not restarted. Returns the task id at once.
   */
  function detach({ kind = 'source_read', tool, args = {}, promise, startedAt = now() }) {
    const id = `task_${randomBytes(6).toString('hex')}`, at = now();
    db.prepare("INSERT INTO tasks (id, kind, tool, args, status, started_at, detached_at) VALUES (?, ?, ?, ?, 'running', ?, ?)").run(id, kind, String(tool), JSON.stringify(args ?? {}), Math.round(startedAt), at);
    const done = Promise.resolve(promise).then(outcomeOf, error => ({ error: String(error?.message ?? error).slice(0, 600) })).then(({ payload, error }) => {
      pending.delete(id);
      if (closed) return null;
      const end = now(), json = payload === undefined || payload === null ? null : JSON.stringify(payload), tooBig = json !== null && Buffer.byteLength(json) > maxResultBytes;
      finish.run(error ? 'failed' : 'done', end, Math.round(end - startedAt), tooBig ? null : json, error ?? null, tooBig ? `the result was ${Buffer.byteLength(json)} bytes, over the ${maxResultBytes}-byte limit, so it was not kept; ask the source again` : null, id);
      return view(row(id));
    });
    pending.set(id, done);
    return id;
  }

  /** Resolves with the task once it is no longer running (immediately for a finished or lost task). */
  const settled = id => pending.get(id) ?? Promise.resolve(view(row(id)));
  const get = id => view(row(id));
  const list = ({ status = null, limit = LIST_LIMIT } = {}) => db.prepare(`SELECT * FROM tasks ${status ? 'WHERE status=?' : ''} ORDER BY detached_at DESC LIMIT ?`)
    .all(...(status ? [status] : []), Math.min(Math.max(Number(limit) || LIST_LIMIT, 1), 100)).map(r => view(r));

  const lookup = id => { if (!ID.test(String(id ?? ''))) throw new Error('A task id looks like task_ followed by 12 hex characters'); const t = row(id); if (!t) throw new Error(`No task ${id}; task_status lists recent ones`); return t; };
  function taskStatus({ id } = {}) {
    if (id) return { kind: 'task_status', tasks: [view(lookup(id))] };
    return { kind: 'task_status', tasks: list({}), note: 'Background tasks, newest first. A detached read keeps running after its turn; task_result returns what it found.' };
  }
  function taskResult({ id } = {}) {
    const t = view(lookup(id), true);
    if (t.status === 'done' && t.result) return { ...t.result, task: { id: t.id, tool: t.tool, args: t.args, finished_at: t.finished_at, ms: t.ms } };
    const why = { running: `still running after ${Math.round((now() - t.started_at) / 1000)} s; check again shortly`, failed: `the read failed: ${t.error}`, lost: t.note, done: t.note ?? 'it finished with no payload' }[t.status];
    return { kind: 'task_status', tasks: [t], note: `No result for ${t.id}: ${why}.` };
  }

  const schema = props => ({ type: 'object', properties: props, additionalProperties: false });
  const idProp = { id: { type: 'string', pattern: ID.source } };
  const tools = () => [
    { name: 'task_status', description: 'List background tasks (newest first) or show one by id: a source read that ran past its deadline keeps running as a task after its turn. Shows status (running, done, failed, lost) and timings, not the result.', inputSchema: schema(idProp), annotations: { readOnlyHint: true }, handler: taskStatus },
    { name: 'task_result', description: 'The stored result of a finished background task, by the id a timed-out read reported (task_…). Returns what the read found without asking the source again; says so if it is still running, failed or was lost.', inputSchema: { ...schema(idProp), required: ['id'] }, annotations: { readOnlyHint: true }, handler: taskResult },
  ];

  return { detach, settled, get, list, tools, close: () => { closed = true; db.close(); } };
}
