// Async tasks (brief §15 steps 1–3, realigned 2026-11-10): one registry of detached work. A task is a tool call whose
// promise the turn declines to await: started by the model (start_async_task) or detached by a source read that ran
// past its deadline (source-calls.mjs). The host composes this, as it does source-calls; core runs without it.
//
// - States: queued → running → done | failed | cancelled | superseded, plus lost (an amendment to §15B, recorded in
//   web/research/AGENTS.md): a task that was queued or running when the workspace stopped is marked lost on the next
//   start and is never re-run (§15D defers crash recovery). waiting_approval belongs to §15 step 6 and is not reached.
// - Budget: at most LIMIT tasks run at once; the rest wait queued and start in order as running ones finish. A
//   detached read is already in flight, so it starts running even past the budget and counts toward it.
// - Provenance on every task (§15B): who started or steered it, and the trigger event of the turn (§16). Only the
//   model's own calls (the orchestrator) and the deadline can start a task; fetched content has no path to these tools.
// - Results are evidence handles plus a bounded summary (§15B), never the payload inline: check_async_task reads the
//   payload back from the evidence store, so the loop shapes and grounds it like any tool result.
// - Dedup: starting a task identical (tool and canonical arguments) to one queued or running returns that task.
// - Subagents (§15 step 5): kind 'agent' runs a nested turn the host provides (runAgent) on a child thread
//   (<thread>:<task id>), with only the parent turn's read-only tools and never the task tools, so it is one level
//   deep and never wider than its parent. Steering takes an instruction: interrupt restarts with the brief plus the
//   correction; enqueue runs the instruction after the task ends, with that task's result in its brief. The answer
//   carries the subagent's tool results (sources), so the parent turn grounds and cites its figures like its own.
// - Live progress (after T3 Code's subagent row): progress(id, text) sets a running task's one-line progress (a
//   subagent's current step or the tail of its draft); listeners hear it at most every PROGRESS_MS, and
//   eventStream(id, write, end) streams one task's views as NDJSON until it ends, for a chat whose turn is over.
// - Results come back (owner, 2026-11-10): check_async_task can wait (wait_seconds, up to MAX_WAIT_S) so a turn can
//   start subagents and collect them in the same answer, as other harnesses do. A task that lands after its turn ended
//   wakes its open chat once: wakeFor(threadId, taskId) checks that the task is that thread's, has ended, was started
//   by a person's turn (never by another wake turn) and has not been delivered or woken, and returns the question the
//   server asks; the wake turn reads only (its question asks to save nothing, so the write gates stay closed).
// - Report-back (§15 step 4): subscribe(fn) hears every state change (the host streams it to the open chat as a card
//   update); inFlight() is the desk header's In flight slice; deliver(threadId) hands each finished task of a thread
//   to the turn loop once, as a step-boundary note (check_async_task counts as delivery).
// - Store: <home>/async-tasks.sqlite (0600), its own file beside research.sqlite (a recorded deviation from §15B's
//   one store: research.sqlite belongs to the host's research-jobs, and this package never reaches into the host).
import { chmodSync, mkdirSync } from 'node:fs';
import { join } from 'node:path';
import { randomBytes } from 'node:crypto';
import { DatabaseSync } from 'node:sqlite';

export const LIMIT = 4, SUMMARY_CHARS = 600, BRIEF_CHARS = 2000, SOURCES = 12, PROGRESS_MS = 250, MAX_WAIT_S = 30;
export const TASK_TOOLS = Object.freeze(['start_async_task', 'check_async_task', 'update_async_task', 'cancel_async_task', 'list_async_tasks']);
export const STATES = Object.freeze(['queued', 'running', 'done', 'failed', 'cancelled', 'superseded', 'lost']);
const ID = /^task_[0-9a-f]{12}$/, OPEN = "status IN ('queued','running')";
const canonical = v => (Array.isArray(v) ? v.map(canonical) : v && typeof v === 'object' ? Object.fromEntries(Object.keys(v).sort().map(k => [k, canonical(v[k])])) : v);
/** A subagent's answer from its stored summary (bounded JSON, possibly cut off), as one plain line. */
const answerOf = summary => { const m = /"answer":"((?:[^"\\]|\\.)*)/.exec(summary); if (!m) return undefined; try { return JSON.parse(`"${m[1].replace(/\\$/, '')}"`).slice(0, 300); } catch { return m[1].slice(0, 300); } };
const keyOf = (tool, args) => `${tool}\n${JSON.stringify(canonical(args ?? {}))}`;

/** What a tool response holds: its structured payload or text, else the error. Accepts a JSON-RPC response or a bare payload. */
function outcomeOf(response) {
  const r = response?.jsonrpc ? response.result : { structuredContent: response };
  const message = response?.error?.message ?? (r?.isError ? r.content?.find(c => c.type === 'text')?.text ?? 'the tool returned an error' : null);
  if (message) return { error: String(message).slice(0, 600) };
  return { payload: r?.structuredContent ?? (r?.content?.length ? { kind: 'text', text: r.content.filter(c => c.type === 'text').map(c => c.text).join('\n') } : null) };
}

export function createAsyncTasks({ home, now = () => Date.now(), limit = LIMIT }) {
  mkdirSync(home, { recursive: true, mode: 0o700 });
  const path = join(home, 'async-tasks.sqlite'), db = new DatabaseSync(path);
  db.exec('PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;');
  chmodSync(path, 0o600);
  db.exec(`CREATE TABLE IF NOT EXISTS async_tasks (id TEXT PRIMARY KEY, kind TEXT NOT NULL, name TEXT, tool TEXT NOT NULL, args TEXT NOT NULL, key TEXT NOT NULL,
    status TEXT NOT NULL, provenance TEXT NOT NULL, trigger TEXT, thread_id TEXT, after TEXT, superseded_by TEXT, created_at INTEGER NOT NULL, started_at INTEGER,
    finished_at INTEGER, ms INTEGER, evidence_id TEXT, summary TEXT, error TEXT, note TEXT)`);
  for (const col of ['delivered_at INTEGER', 'woken_at INTEGER']) { try { db.exec(`ALTER TABLE async_tasks ADD COLUMN ${col}`); } catch { /* already there */ } }
  db.prepare(`UPDATE async_tasks SET status='lost', note='the workspace stopped before it finished; it is not re-run' WHERE ${OPEN}`).run();
  const live = new Map(), listeners = new Set(), progressOf = new Map(); // live: id -> { controller, settled, run, evidence }; progressOf: id -> { text, at, timer }
  let closed = false;
  const row = id => db.prepare('SELECT * FROM async_tasks WHERE id=?').get(String(id ?? ''));
  const set = (id, fields) => { db.prepare(`UPDATE async_tasks SET ${Object.keys(fields).map(k => `${k}=?`).join(', ')} WHERE id=?`).run(...Object.values(fields), id); if ('status' in fields) { if (fields.status !== 'running') { clearTimeout(progressOf.get(id)?.timer); progressOf.delete(id); } changed(id); } };
  function changed(id) { const t = view(row(id)); for (const fn of listeners) { try { fn(t); } catch { /* a listener never breaks the registry */ } } }
  const view = r => r && { id: r.id, kind: r.kind, name: r.name ?? undefined, tool: r.tool, args: JSON.parse(r.args), status: r.status, provenance: JSON.parse(r.provenance), trigger: r.trigger ? JSON.parse(r.trigger) : null,
    created_at: r.created_at, started_at: r.started_at, finished_at: r.finished_at, ms: r.ms, ...(r.after ? { after: r.after } : {}), ...(r.superseded_by ? { superseded_by: r.superseded_by } : {}),
    ...(r.thread_id ? { thread_id: r.thread_id } : {}), ...(r.delivered_at || r.woken_at ? { reported: true } : {}), ...(r.evidence_id ? { evidence_id: r.evidence_id } : {}),
    ...(progressOf.get(r.id)?.text ? { progress: progressOf.get(r.id).text } : {}), ...(r.kind === 'agent' && r.summary ? { result: answerOf(r.summary) } : {}), ...(r.summary ? { summary: r.summary } : {}), ...(r.error ? { error: r.error } : {}), ...(r.note ? { note: r.note } : {}) };
  const running = () => db.prepare("SELECT COUNT(*) n FROM async_tasks WHERE status='running'").get().n;

  function land(id, outcome) {
    if (closed) return null;
    const t = row(id), entry = live.get(id);
    live.delete(id);
    if (!t || t.status !== 'running') return view(t); // cancelled or superseded meanwhile: no result
    const end = now(), ms = Math.round(end - (t.started_at ?? t.created_at));
    let json = null, handle = null;
    if (!outcome.error) {
      try {
        json = outcome.payload == null ? null : JSON.stringify(outcome.payload);
        handle = json && entry?.evidence ? entry.evidence.put({ tool: t.tool, args: JSON.parse(t.args), payload: outcome.payload, threadId: t.thread_id }) : null;
      } catch (error) {
        outcome = { error: `Could not retain task result: ${String(error?.message ?? error).slice(0, 540)}` };
      }
    }
    if (outcome.error) set(id, { status: 'failed', finished_at: end, ms, error: outcome.error });
    else {
      set(id, { status: 'done', finished_at: end, ms, evidence_id: handle, summary: json ? json.slice(0, SUMMARY_CHARS) : null,
        note: json && !handle ? (entry?.evidence ? 'the result was over the evidence store\'s size limit, so only its summary was kept' : 'no evidence store was attached, so only the summary was kept') : null });
    }
    pump();
    return view(row(id));
  }
  function begin(id, run, evidence) {
    const controller = new AbortController();
    set(id, { status: 'running', started_at: now() });
    let call; // called now, so the tool starts with the task
    try { call = Promise.resolve(run(controller.signal, id)); } catch (e) { call = Promise.reject(e); }
    const settled = call.then(outcomeOf, e => ({ error: String(e?.message ?? e).slice(0, 600) })).then(o => land(id, o));
    live.set(id, { controller, settled, evidence });
  }
  /** Start queued tasks in creation order while the budget allows; a task waiting on another starts only after it ends. */
  function pump() {
    if (closed) return;
    for (const t of db.prepare("SELECT * FROM async_tasks WHERE status='queued' ORDER BY created_at, rowid").all()) {
      if (running() >= limit) return;
      const prev = t.after ? row(t.after) : null, entry = live.get(t.id);
      if (prev && ['queued', 'running'].includes(prev.status)) continue;
      if (!entry?.run) continue;
      begin(t.id, entry.run, entry.evidence);
    }
  }
  function insert({ kind = 'tool', name = null, tool, args = {}, status, provenance, trigger = null, threadId = null, after = null, startedAt = null }) {
    const id = `task_${randomBytes(6).toString('hex')}`;
    db.prepare(`INSERT INTO async_tasks (id, kind, name, tool, args, key, status, provenance, trigger, thread_id, after, created_at, started_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`)
      .run(id, kind, name, String(tool), JSON.stringify(args ?? {}), keyOf(tool, args), status, JSON.stringify(provenance), trigger ? JSON.stringify(trigger) : null, threadId, after, now(), startedAt);
    changed(id);
    return id;
  }

  /** Start a task (queued under the budget). run(signal) returns a JSON-RPC response or a payload. Identical open task: returned instead. */
  function start({ kind = 'tool', tool, args = {}, run, name = null, provenance, trigger = null, threadId = null, evidence = null, after = null, prepare = null }) {
    const same = after ? null : db.prepare(`SELECT * FROM async_tasks WHERE key=? AND thread_id IS ? AND ${OPEN} ORDER BY created_at LIMIT 1`).get(keyOf(tool, args),threadId);
    if (same) return { ...view(same), deduplicated: true };
    const id = insert({ kind, name, tool, args, status: 'queued', provenance, trigger, threadId, after });
    if(!prepareTask(id,prepare))return view(row(id));
    live.set(id, { run, evidence });
    pump();
    return view(row(id));
  }
  /** Detach a read already in flight (its promise is not restarted, and cannot be aborted). Returns the task id at once. */
  function detach({ tool, args = {}, promise, startedAt = now(), provenance, trigger = null, threadId = null, evidence = null }) {
    const id = insert({ tool, args, status: 'running', provenance, trigger, threadId, startedAt: Math.round(startedAt) });
    const settled = Promise.resolve(promise).then(outcomeOf, e => ({ error: String(e?.message ?? e).slice(0, 600) })).then(o => land(id, o));
    live.set(id, { controller: null, settled, evidence });
    return id;
  }
  function cancel(id, { status = 'cancelled', by = null, note = null } = {}) {
    const t = row(id);
    if (!t || !['queued', 'running'].includes(t.status)) return view(t);
    const entry = live.get(id);
    entry?.controller?.abort();
    set(id, { status, finished_at: now(), note: note ?? (t.status === 'running' && !entry?.controller ? 'a detached read cannot be stopped; its result will be discarded' : null), ...(by ? { superseded_by: by } : {}) });
    for (const child of db.prepare("SELECT id FROM async_tasks WHERE after=? AND status='queued'").all(id)) cancel(child.id, { note: `the task it waited on was ${status}` });
    if (t.status === 'queued') live.delete(id);
    pump();
    return view(row(id));
  }
  /** Steer a tool task (§15B): interrupt restarts it with the corrected arguments and marks the old run superseded;
   *  enqueue starts the follow-up only after this task ends. */
  function update(id, { args = {}, strategy = 'interrupt', provenance, trigger = null, threadId = null, run, evidence = null, prepare = null }) {
    const t = row(id);
    if (!t) throw new Error(`No task ${id}`);
    const merged = { ...JSON.parse(t.args), ...args };
    if (strategy === 'enqueue') return start({ kind: t.kind, tool: t.tool, args: merged, run, provenance, trigger, threadId, evidence, after: id,prepare });
    if (!['queued', 'running'].includes(t.status)) throw new Error(`Task ${id} is ${t.status}; interrupt steers only a queued or running task (use enqueue, or start a new one)`);
    const next = insert({ kind: t.kind, tool: t.tool, args: merged, status: 'queued', provenance, trigger, threadId });
    if(!prepareTask(next,prepare))return view(row(next));
    live.set(next, { run, evidence });
    cancel(id, { status: 'superseded', by: next, note: 'steered: restarted with corrected arguments' });
    pump();
    return view(row(next));
  }

  const settled = id => live.get(id)?.settled ?? Promise.resolve(view(row(id)));
  function prepareTask(id,prepare){try{prepare?.(view(row(id)));return true;}catch(error){set(id,{status:'failed',finished_at:now(),error:'Could not retain task definition: '+String(error.message).slice(0,400)});return false;}}
  function restoreQueuedAgent({id,run,evidence}){
    const t=row(id);if(!t||t.kind!=='agent'||t.status!=='lost'||t.started_at!==null||live.has(id))throw Error('Task is not an unstarted child agent');
    live.set(id,{run,evidence});set(id,{status:'queued',note:'Restored the queued child definition'});pump();return view(row(id));
  }
  function restoreAgent({id,promise,evidence,controller}){
    const t=row(id);if(!t||t.kind!=='agent'||!['lost','running','queued'].includes(t.status)||live.has(id))throw Error('Task is not a recoverable child agent');
    set(id,{status:'running',note:'Resuming from the retained child-session journal'});
    const settled=Promise.resolve(promise).then(outcomeOf,e=>({error:String(e?.message??e).slice(0,600)})).then(o=>land(id,o));
    live.set(id,{controller,settled,evidence});return settled;
  }
  /** A running task's one-line progress; listeners hear it at most every PROGRESS_MS (the last text always lands). */
  function progress(id, text) {
    if (closed || row(id)?.status !== 'running') return;
    const p = progressOf.get(id) ?? { at: 0, timer: null };
    p.text = String(text ?? '').replace(/\s+/g, ' ').trim().slice(0, 200);
    progressOf.set(id, p);
    const wait = PROGRESS_MS - (now() - p.at);
    if (wait <= 0) { p.at = now(); changed(id); } else if (!p.timer) p.timer = setTimeout(() => { p.timer = null; p.at = now(); if (progressOf.get(id) === p) changed(id); }, wait);
  }
  /** Stream one task's views as NDJSON lines until it is no longer queued or running; returns a stop function. */
  function eventStream(id, write, end) {
    const first = view(row(id));
    if (!first) { end(); return () => {}; }
    write(JSON.stringify(first));
    if (!['queued', 'running'].includes(first.status)) { end(); return () => {}; }
    const stop = subscribe(t => { if (t?.id !== id) return; write(JSON.stringify(t)); if (!['queued', 'running'].includes(t.status)) { stop(); end(); } });
    return stop;
  }
  const subscribe = fn => { listeners.add(fn); return () => listeners.delete(fn); };
  const age = s => { const m = Math.round((now() - s) / 60000); return m < 1 ? 'under a minute' : m < 90 ? `${m} min` : `${Math.round(m / 60)} h`; };
  /** One line per unfinished task, newest first, for the desk header's In flight slice. */
  const inFlight = ({ limit: n = 6 } = {}) => db.prepare(`SELECT * FROM async_tasks WHERE ${OPEN} ORDER BY created_at DESC LIMIT ?`).all(n)
    .map(r => `${r.id} ${r.name ? `"${r.name}" ` : ''}${r.tool} ${r.status} for ${age(r.created_at)}${r.after ? `, waiting on ${r.after}` : ''}`);
  /** Whether a landed task may wake its open chat, once; returns { task_id, question } or throws with the reason. */
  function wakeFor(threadId, taskId) {
    const t = row(taskId);
    if (!t || !ID.test(String(taskId)) || t.thread_id !== threadId) throw new Error('No such task in this conversation');
    if (!['done', 'failed', 'lost'].includes(t.status)) throw new Error(`Task ${t.id} is ${t.status}`);
    if (JSON.parse(t.trigger || 'null')?.kind !== 'user_message') throw new Error('Only a task started by a person\'s turn wakes the chat');
    if (t.delivered_at || t.woken_at) throw new Error(`Task ${t.id} was already reported`);
    set(t.id, { woken_at: now() });
    return { task_id: t.id, question: `Background task ${t.id} (${t.kind === 'agent' ? 'subagent' : t.tool}) ${t.status === 'done' ? 'finished' : t.status}. Tell me what it found.` };
  }
  /** Each finished task of a thread, once: the notes the turn loop injects at its next step boundary. */
  function deliver(threadId,{mark=true}={}) {
    if (closed || !threadId) return [];
    const rows = db.prepare("SELECT * FROM async_tasks WHERE thread_id=? AND status IN ('done','failed','lost') AND delivered_at IS NULL ORDER BY finished_at, created_at").all(threadId);
    if(mark)for (const r of rows) set(r.id, { delivered_at: now() });
    return rows.map(r => `Background task ${r.id} (${r.tool}) ${r.status === 'done' ? `finished: ${String(r.summary ?? 'no payload').slice(0, 240)}${r.evidence_id ? ` (evidence ${r.evidence_id}; check_async_task ${r.id} returns the full result)` : ''}` : r.status === 'failed' ? `failed: ${r.error}` : `was lost: ${r.note}`}`);
  }
  function acknowledgeNotes(threadId,notes){
    for(const note of notes){const id=/^Background task (task_[0-9a-f]{12}) /.exec(note)?.[1];const t=id&&row(id);if(t?.thread_id===threadId&&!t.delivered_at)set(id,{delivered_at:now()});}
  }
  const ready=()=>db.prepare("SELECT * FROM async_tasks WHERE status IN ('done','failed','lost') AND delivered_at IS NULL AND woken_at IS NULL ORDER BY created_at").all().map(view).filter(t=>t.trigger?.kind==='user_message');
  const get = id => view(row(id));
  const list = ({ status = null, threadId = null, limit: n = 20 } = {}) => db.prepare(`SELECT * FROM async_tasks WHERE (? IS NULL OR status=?) AND (? IS NULL OR thread_id=?) ORDER BY created_at DESC, rowid DESC LIMIT ?`)
    .all(status, status, threadId, threadId, Math.min(Math.max(Number(n) || 20, 1), 100)).map(view);

  /**
   * The five task tools (§15B), bound to one turn: its thread, trigger event, evidence store and tool list. A task can
   * start only a read-only tool the turn itself may call (isRead). kind 'agent' (subagents) is §15 step 5, not built.
   */
  function tools({ threadId = null, trigger = null, evidence = null, turnTools = [], isRead = t => t?.annotations?.readOnlyHint === true, runAgent = null, prepareAgent = null } = {}) {
    const byName = new Map(turnTools.map(t => [t.name, t])), orchestrator = via => ({ class: 'orchestrator', via, thread_id: threadId });
    const runner = name => { const t = byName.get(name); if (!t) throw new Error(`${name} is not a tool this turn can call`); if (!isRead(t)) throw new Error(`${name} is not a read-only tool; a background task only runs reads (approval classes are unchanged)`); return (args, signal) => t.handler(args, { signal }); };
    const lookup = id => { if (!ID.test(String(id ?? ''))) throw new Error('A task id looks like task_ followed by 12 hex characters'); const t = row(id); if (!t||t.thread_id!==threadId) throw new Error(`No task ${id} in this conversation; list_async_tasks shows its recent tasks`); return t; };
    const agentTools = turnTools.filter(t => isRead(t) && !TASK_TOOLS.includes(t.name));
    const prepareChild=task=>prepareAgent?.({taskId:task.id,brief:task.args.brief,afterTaskId:task.after??null,tools:agentTools});
    const brief = (text, label = 'brief') => { const b = String(text ?? '').trim(); if (!b || b.length > BRIEF_CHARS) throw new Error(`a subagent task needs a ${label} of 1 to ${BRIEF_CHARS} characters`); return b; };
    const agentRun = text => (signal, id) => { if (!runAgent) throw new Error('subagents are not available in this workspace'); return Promise.resolve(runAgent({ brief: text, tools: agentTools, signal, threadId: `${threadId}:${id}`, progress: line => progress(id, line) })).then(r => { const out = r && typeof r === 'object' ? r : { answer: r }; return { kind: 'agent_answer', answer: String(out.answer ?? ''), brief: text, sources: (out.calls ?? []).filter(c => c?.payload && typeof c.payload === 'object' && !c.payload.error).slice(0, SOURCES).map(c => ({ tool: c.tool, args: c.args ?? {}, result: c.payload })) }; }); };
    const idProp = { task_id: { type: 'string', pattern: ID.source } }, obj = (props, required = []) => ({ type: 'object', properties: props, required, additionalProperties: false });
    function startTask({ kind = 'tool', tool, args = {}, brief: text, name = null }) {
      if (kind === 'agent') {
        if (!runAgent) throw new Error('subagents are not available in this workspace');
        const b = brief(text);
        return { kind: 'async_task', task: start({ kind: 'agent', tool: 'agent', args: { brief: b }, name, run: agentRun(b), provenance: orchestrator('start_async_task'), trigger, threadId, evidence,prepare:prepareChild }) };
      }
      if (kind !== 'tool') throw new Error('kind is "tool" or "agent"');
      const run = runner(tool);
      return { kind: 'async_task', task: start({ tool, args, name, run: signal => run(args, signal), provenance: orchestrator('start_async_task'), trigger, threadId, evidence }) };
    }
    async function checkTask({ task_id, wait_seconds = 0 }) {
      const wait = Math.min(Math.max(Number(wait_seconds) || 0, 0), MAX_WAIT_S), id = lookup(task_id).id;
      if (wait && ['queued', 'running'].includes(row(id).status)) await Promise.race([settled(id), new Promise(r => { const timer = setTimeout(r, wait * 1000); timer.unref?.(); })]);
      const t = view(row(id));
      if (['done', 'failed'].includes(t.status)) set(t.id, { delivered_at: now() });
      if (t.status === 'done' && t.evidence_id && evidence) { try { const e = evidence.get(t.evidence_id); return { ...(e.payload && typeof e.payload === 'object' ? e.payload : { value: e.payload }), task: t }; } catch { /* fall through to the summary */ } }
      const why = { queued: t.after ? `waiting for ${t.after} to finish` : 'waiting for a free slot', running: `running for ${Math.round((now() - (t.started_at ?? t.created_at)) / 1000)} s; check again shortly`, failed: `it failed: ${t.error}`, cancelled: 'it was cancelled and emits no result', superseded: `it was steered; ${t.superseded_by} replaced it`, lost: t.note, done: t.note ?? 'it finished with no payload' }[t.status];
      return { kind: 'async_task', task: t, note: `${t.id} is ${t.status}: ${why}.` };
    }
    function updateTask({ task_id, args = {}, instruction, update_strategy = 'interrupt' }) {
      const t = lookup(task_id), via = orchestrator(`update_async_task:${update_strategy}`);
      if (t.kind === 'agent') {
        const say = brief(instruction, 'instruction'), orig = JSON.parse(t.args).brief;
        if (update_strategy === 'enqueue') return { kind: 'async_task', task: update(t.id, { args: { brief: say }, strategy: 'enqueue', provenance: via, trigger, threadId, evidence,prepare:prepareChild,
          run: (signal, id) => { const prev = view(row(t.id)); return agentRun(`${say}${prev.summary ? `\n\nEarlier result (task ${prev.id}, ${prev.status}): ${prev.summary}` : ''}`)(signal, id); } }) };
        const steered = `${orig}\n\nSteering from the desk: ${say}`;
        return { kind: 'async_task', task: update(t.id, { args: { brief: steered }, strategy: 'interrupt', run: agentRun(steered), provenance: via, trigger, threadId, evidence,prepare:prepareChild }) };
      }
      if (instruction != null && !Object.keys(args).length) throw new Error('a tool task is steered with corrected args, not an instruction');
      const run = runner(t.tool), merged = { ...JSON.parse(t.args), ...args };
      return { kind: 'async_task', task: update(t.id, { args, strategy: update_strategy, run: signal => run(merged, signal), provenance: via, trigger, threadId, evidence }) };
    }
    return [
      { name: 'start_async_task', description: 'Start background work and get its task id at once; the turn keeps working. kind "tool" runs one read-only tool with args; kind "agent" gives a subagent a brief to answer with this turn\'s read-only tools (it cannot start tasks or save anything). For a question with independent parts (several assets, venues or periods), start one subagent per part, then collect each with check_async_task and wait_seconds before answering. At most 4 run together, the rest queue. An identical queued or running task is returned instead of a second one.', inputSchema: obj({ kind: { type: 'string', enum: ['tool', 'agent'] }, tool: { type: 'string', maxLength: 80 }, args: { type: 'object' }, brief: { type: 'string', maxLength: BRIEF_CHARS }, name: { type: 'string', maxLength: 80 } }), handler: startTask },
      { name: 'check_async_task', description: 'One background task by id (task_…): its state, and when done, the result it found, read back from the evidence store without asking the source again. wait_seconds (up to 30) first waits for a queued or running task to finish.', inputSchema: obj({ ...idProp, wait_seconds: { type: 'number', minimum: 0, maximum: MAX_WAIT_S } }, ['task_id']), annotations: { readOnlyHint: true }, handler: checkTask },
      { name: 'update_async_task', description: 'Steer a background task. A tool task takes corrected args; a subagent takes an instruction. update_strategy "interrupt" (default) restarts it with the correction and marks the old run superseded; "enqueue" runs the follow-up only after it ends (a subagent follow-up sees the earlier result).', inputSchema: obj({ ...idProp, args: { type: 'object' }, instruction: { type: 'string', maxLength: BRIEF_CHARS }, update_strategy: { type: 'string', enum: ['interrupt', 'enqueue'] } }, ['task_id']), handler: updateTask },
      { name: 'cancel_async_task', description: 'Cancel a queued or running background task. A cancelled task emits no result.', inputSchema: obj(idProp, ['task_id']), handler: ({ task_id }) => ({ kind: 'async_task', task: cancel(lookup(task_id).id, { note: null }) }) },
      { name: 'list_async_tasks', description: 'Background tasks, newest first: id, tool, state, age. Optionally filter by status.', inputSchema: obj({ status: { type: 'string', enum: [...STATES] } }), annotations: { readOnlyHint: true }, handler: ({ status = null } = {}) => ({ kind: 'async_tasks', tasks: list({ status,threadId }) }) },
    ];
  }

  return { start, detach, cancel, update, settled, restoreAgent, restoreQueuedAgent, get, list, tools, subscribe, inFlight, deliver, acknowledgeNotes, ready, wakeFor, progress, eventStream, close: () => { closed = true; for (const p of progressOf.values()) clearTimeout(p.timer); for (const e of live.values()) e.controller?.abort(); live.clear(); db.close(); } };
}
