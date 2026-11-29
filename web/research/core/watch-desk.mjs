// Watches and schedules (2026-11-08). A watch measures one thing on a cadence (a price, funding, a prediction-market
// price, a cross-venue gap, whether a rule fires), keeps every sample, and raises an alert when its condition turns
// true. A schedule runs one read-only research tool on a cadence as a background job. State lives in
// <home>/watches.sqlite. Checks run inside the workspace process: when it is not running, nothing is checked, and the
// first check after it starts says how long the gap was. An alert reaches the owner as a macOS notification (title
// and value passed as arguments, never through a shell) and in the desk header. With a reputation store, each alert is
// also a hit of its trigger, graded later on what the price did next (trigger-reputation.mjs).
import { chmodSync, mkdirSync } from 'node:fs';
import { join } from 'node:path';
import { randomUUID } from 'node:crypto';
import { execFile } from 'node:child_process';
import { DatabaseSync } from 'node:sqlite';

export const WATCH_KINDS = Object.freeze({ price: 'a price: asset and kind (crypto, perp, equity, fx, rate)', funding: 'Hyperliquid funding annualized for a coin', kalshi: 'a Kalshi market midpoint (ticker)', polymarket: 'a Polymarket outcome midpoint (token_id)', divergence: 'Kalshi minus Polymarket midpoint in points (ticker, token_id)', rule: 'whether a series rule fires on the latest bar (1 or 0)' });
const round = (v, d = 6) => (Number.isFinite(v) ? Math.round(v * 10 ** d) / 10 ** d : null);

export function osNotify(title, message) {
  if (process.env.NODE_TEST_CONTEXT || process.env.RESEARCH_WATCH_NOTIFY === '0' || process.platform !== 'darwin') return Promise.resolve(false);
  return new Promise((resolve, reject) => {
    execFile('osascript', ['-e', 'on run argv', '-e', 'display notification (item 2 of argv) with title (item 1 of argv)', '-e', 'end run', String(title).slice(0, 80), String(message).slice(0, 200)], error => error ? reject(error) : resolve(true));
  });
}

export function holds(condition, value, previous) {
  if (!Number.isFinite(value)) return false;
  const { op, value: v } = condition;
  if (op === '>') return value > v;
  if (op === '<') return value < v;
  if (op === 'crosses') return Number.isFinite(previous) && (previous - v) * (value - v) < 0;
  if (op === 'moves_pct') return Number.isFinite(condition.base) && Math.abs(value / condition.base - 1) * 100 >= v;
  return false;
}

/**
 * The trigger an alert counts toward and how it is graded: a flow watch carries its frozen trigger in its spec; any
 * other watch is graded as continuation in the direction its condition points (above a level: up; below: down; a
 * cross or a percent move: the way the value went). `refOf` names the price the hit is graded on, or null.
 */
export function alertTrigger(w, value, previous, refOf) {
  const ref = refOf(w);
  if (!ref) return null;
  if (w.spec.trigger) return { trigger: w.spec.trigger, ref, direction: w.spec.direction, horizon_minutes: w.spec.horizon_minutes ?? 60, cost_bps: w.spec.cost_bps ?? 10, definition: w.spec.definition ?? { metric: w.spec.metric, condition: w.condition } };
  const { op } = w.condition;
  const direction = op === '>' ? 1 : op === '<' ? -1 : op === 'crosses' ? Math.sign(value - previous) : Math.sign(value - w.condition.base);
  if (!direction) return null;
  const horizon = w.every_minutes >= 240 ? 1440 : 60;
  return { trigger: `watch:${w.kind}:${op}`, ref, direction, horizon_minutes: horizon, cost_bps: 10, definition: { kind: w.kind, condition: { op, value: w.condition.value }, graded_as: 'continuation in the direction the condition points', horizon_minutes: horizon, cost_bps: 10 } };
}

export function createWatchDesk({ home, jobs, probes, runTool, readOnlyTools = () => [], now = () => Date.now(), notify = osNotify, tickMs = 60_000, reputation = null, refOf = () => null }) {
  mkdirSync(home, { recursive: true, mode: 0o700 });
  const path = join(home, 'watches.sqlite'), db = new DatabaseSync(path);
  chmodSync(path, 0o600);
  db.exec(`CREATE TABLE IF NOT EXISTS watches (id TEXT PRIMARY KEY, name TEXT NOT NULL, kind TEXT NOT NULL, spec TEXT NOT NULL, condition TEXT NOT NULL, every_minutes INTEGER NOT NULL, status TEXT NOT NULL,
      created_at INTEGER NOT NULL, last_check_at INTEGER, last_value REAL, last_state INTEGER, last_error TEXT);
    CREATE TABLE IF NOT EXISTS watch_samples (watch_id TEXT NOT NULL, at INTEGER NOT NULL, value REAL, state INTEGER, error TEXT, gap_minutes REAL);
    CREATE INDEX IF NOT EXISTS watch_samples_by_watch ON watch_samples(watch_id, at);
    CREATE TABLE IF NOT EXISTS alerts (id TEXT PRIMARY KEY, watch_id TEXT NOT NULL, at INTEGER NOT NULL, value REAL, message TEXT NOT NULL, seen INTEGER NOT NULL DEFAULT 0, notified INTEGER NOT NULL DEFAULT 0);
    CREATE TABLE IF NOT EXISTS schedules (id TEXT PRIMARY KEY, label TEXT NOT NULL, tool TEXT NOT NULL, args TEXT NOT NULL, every_minutes INTEGER NOT NULL, status TEXT NOT NULL, created_at INTEGER NOT NULL, last_run_at INTEGER, last_job_id TEXT);`);
  if (!db.prepare('PRAGMA table_info(alerts)').all().some(column => column.name === 'notification_status')) db.exec("ALTER TABLE alerts ADD COLUMN notification_status TEXT NOT NULL DEFAULT 'unknown'");
  const sec = () => Math.floor(now() / 1000);
  const parse = w => w && { ...w, spec: JSON.parse(w.spec), condition: JSON.parse(w.condition), last_state: w.last_state === null ? null : !!w.last_state };

  async function measure(kind, spec) {
    const probe = probes[kind];
    if (!probe) throw new Error(`kind must be one of ${Object.keys(WATCH_KINDS).join(', ')}`);
    return probe(spec);
  }

  async function check(w) {
    const at = sec(), expected = w.every_minutes * 60, gap = w.last_check_at ? (at - w.last_check_at - expected) / 60 : null;
    let value = null, error = null;
    try { value = await measure(w.kind, w.spec); if (!Number.isFinite(value)) throw new Error('the source returned no number'); }
    catch (e) { error = String(e.message || e).slice(0, 200); }
    const state = error ? null : holds(w.condition, value, w.last_value);
    db.prepare('INSERT INTO watch_samples (watch_id, at, value, state, error, gap_minutes) VALUES (?, ?, ?, ?, ?, ?)').run(w.id, at, value, state === null ? null : state ? 1 : 0, error, gap !== null && gap > 5 ? round(gap, 1) : null);
    db.prepare('UPDATE watches SET last_check_at=?, last_value=COALESCE(?, last_value), last_state=COALESCE(?, last_state), last_error=? WHERE id=?').run(at, value, state === null ? null : state ? 1 : 0, error, w.id);
    // Edge-triggered: an alert when the condition turns true, not on every check while it stays true.
    if (state === true && w.last_state !== true) {
      const message = `${w.name}: ${round(value, 6)} (${w.condition.op} ${w.condition.value})`;
      const id = randomUUID();
      let notificationStatus;
      try { notificationStatus = await notify(`Research watch: ${w.name}`, message) ? 'submitted' : 'unavailable'; }
      catch { notificationStatus = 'failed'; }
      // A successful osascript call does not prove the OS displayed the notification.
      db.prepare('INSERT INTO alerts (id, watch_id, at, value, message, notified, notification_status) VALUES (?, ?, ?, ?, ?, 0, ?)').run(id, w.id, at, value, message, notificationStatus);
      const t = reputation && alertTrigger(w, value, w.last_value, refOf);
      if (t) await reputation.recordHit({ ...t, source: 'watch', source_id: w.id, at, value }).catch(() => null);
    }
    return { value, state, error };
  }

  async function runSchedule(s) {
    db.prepare('UPDATE schedules SET last_run_at=? WHERE id=?').run(sec(), s.id);
    const job = jobs.start('scheduled', s.label, async ({ signal }) => {
      const result = await runTool(s.tool, JSON.parse(s.args), signal);
      const text = JSON.stringify(result ?? null);
      return { tool: s.tool, kind: result?.kind ?? null, bytes: text.length, summary: text.slice(0, 600), schedule_id: s.id };
    });
    db.prepare('UPDATE schedules SET last_job_id=? WHERE id=?').run(job.id, s.id);
    return job;
  }

  let ticking = false;
  /** Check every due watch and run every due schedule once. The timer calls this each minute. */
  async function tick() {
    if (ticking) return { skipped: true };
    ticking = true;
    try {
      const at = sec(), due = db.prepare("SELECT * FROM watches WHERE status='active' AND (last_check_at IS NULL OR last_check_at + every_minutes*60 <= ?)").all(at).map(parse);
      for (const w of due) await check(w);
      const schedules = db.prepare("SELECT * FROM schedules WHERE status='active' AND (last_run_at IS NULL OR last_run_at + every_minutes*60 <= ?)").all(at);
      for (const s of schedules) await runSchedule(s);
      const graded = reputation ? await reputation.gradeDue().catch(e => ({ error: String(e.message || e) })) : null;
      return { watches: due.length, schedules: schedules.length, ...(graded ? { graded } : {}) };
    } finally { ticking = false; }
  }
  let timer = null;
  const start = () => { if (!timer) { timer = setInterval(() => { tick().catch(() => {}); }, tickMs); timer.unref?.(); } };

  async function createWatch({ name, kind, every_minutes = 15, condition, ...spec } = {}) {
    const label = String(name ?? '').trim();
    if (!label || label.length > 80) throw new Error('name must be 1–80 characters');
    if (!['>', '<', 'crosses', 'moves_pct'].includes(condition?.op) || !Number.isFinite(condition?.value)) throw new Error('condition needs op (>, <, crosses, moves_pct) and a numeric value');
    const minutes = Math.min(Math.max(Math.round(Number(every_minutes) || 15), 5), 1440);
    const first = await measure(kind, spec);
    if (!Number.isFinite(first)) throw new Error('the watch could not read a first value; nothing saved');
    const cond = { op: condition.op, value: condition.value, ...(condition.op === 'moves_pct' ? { base: first } : {}) };
    const id = randomUUID();
    db.prepare("INSERT INTO watches (id, name, kind, spec, condition, every_minutes, status, created_at) VALUES (?, ?, ?, ?, ?, ?, 'active', ?)").run(id, label, kind, JSON.stringify(spec), JSON.stringify(cond), minutes, sec());
    const w = parse(db.prepare('SELECT * FROM watches WHERE id=?').get(id)), result = await check(w);
    return { kind: 'watch', watch: describe(parse(db.prepare('SELECT * FROM watches WHERE id=?').get(id))), first: result, note: `Checked every ${minutes} minutes while the research workspace runs; an alert fires when the condition turns true, and again only after it has been false.` };
  }
  const describe = w => ({ id: w.id, name: w.name, kind: w.kind, spec: w.spec, condition: w.condition, every_minutes: w.every_minutes, status: w.status, last_check_at: w.last_check_at, last_value: w.last_value, condition_true: w.last_state, last_error: w.last_error,
    alerts: db.prepare('SELECT COUNT(*) n FROM alerts WHERE watch_id=?').get(w.id).n });
  const listWatches = ({ include_stopped = false } = {}) => ({ kind: 'watches', watches: db.prepare(`SELECT * FROM watches ${include_stopped ? '' : "WHERE status='active'"} ORDER BY created_at DESC`).all().map(parse).map(describe), schedules: listSchedules().schedules, unseen_alerts: db.prepare('SELECT COUNT(*) n FROM alerts WHERE seen=0').get().n });
  function watchStatus({ id, samples = 50 } = {}) {
    const w = parse(db.prepare('SELECT * FROM watches WHERE id=?').get(String(id ?? '')));
    if (!w) throw new Error('No such watch; list_watches shows them');
    const rows = db.prepare('SELECT at, value, state, error, gap_minutes FROM watch_samples WHERE watch_id=? ORDER BY at DESC LIMIT ?').all(w.id, Math.min(Math.max(samples, 1), 500)).reverse();
    return { kind: 'watch_status', watch: describe(w), samples: rows.map(r => ({ ...r, state: r.state === null ? null : !!r.state })), gaps: rows.filter(r => r.gap_minutes).map(r => ({ at: r.at, missed_minutes: r.gap_minutes })),
      note: 'Every check is kept, with its error when the source failed; a gap means the workspace was not running.' };
  }
  function alertHistory({ id, limit = 30, mark_seen = true } = {}) {
    const rows = db.prepare(`SELECT a.*, w.name FROM alerts a JOIN watches w ON w.id=a.watch_id ${id ? 'WHERE a.watch_id=?' : ''} ORDER BY a.at DESC LIMIT ?`).all(...(id ? [id, limit] : [limit]));
    if (mark_seen) db.prepare(`UPDATE alerts SET seen=1 ${id ? 'WHERE watch_id=?' : ''}`).run(...(id ? [id] : []));
    return { kind: 'alerts', alerts: rows.map(a => ({ id: a.id, watch_id: a.watch_id, watch: a.name, at: a.at, value: a.value, message: a.message, seen: !!a.seen, notified: false, notification_status: a.notification_status })), note: 'Submitted means the notification command succeeded; display or receipt is not verified. Earlier delivery status is unknown.' };
  }
  function stopWatch({ id } = {}) {
    const r = db.prepare("UPDATE watches SET status='stopped' WHERE id=? AND status='active'").run(String(id ?? ''));
    if (!r.changes) throw new Error('No active watch with that id');
    return { kind: 'watches', stopped: id, ...listWatches() };
  }
  async function scheduleRun({ tool, args = {}, every_minutes = 60, label } = {}) {
    const allowed = readOnlyTools();
    if (!allowed.includes(tool)) throw new Error(`only read-only research tools can be scheduled; ${tool} is not one`);
    const minutes = Math.min(Math.max(Math.round(Number(every_minutes) || 60), 15), 10080), id = randomUUID();
    db.prepare("INSERT INTO schedules (id, label, tool, args, every_minutes, status, created_at) VALUES (?, ?, ?, ?, ?, 'active', ?)").run(id, String(label || `${tool} every ${minutes} min`).slice(0, 120), tool, JSON.stringify(args ?? {}), minutes, sec());
    const job = await runSchedule(db.prepare('SELECT * FROM schedules WHERE id=?').get(id));
    return { kind: 'schedule', schedule: listSchedules().schedules.find(s => s.id === id), first_job: job, note: 'Runs while the research workspace runs; each run is a background job with its result summary (job_status shows them, kind scheduled).' };
  }
  const listSchedules = () => ({ kind: 'schedules', schedules: db.prepare("SELECT * FROM schedules WHERE status='active' ORDER BY created_at DESC").all().map(s => ({ id: s.id, label: s.label, tool: s.tool, args: JSON.parse(s.args), every_minutes: s.every_minutes, last_run_at: s.last_run_at, last_job_id: s.last_job_id })) });
  function stopSchedule({ id } = {}) {
    const r = db.prepare("UPDATE schedules SET status='stopped' WHERE id=? AND status='active'").run(String(id ?? ''));
    if (!r.changes) throw new Error('No active schedule with that id');
    return listSchedules();
  }
  const summary = () => ({ active_watches: db.prepare("SELECT COUNT(*) n FROM watches WHERE status='active'").get().n, unseen_alerts: db.prepare('SELECT COUNT(*) n FROM alerts WHERE seen=0').get().n, latest_alert: db.prepare('SELECT message, at FROM alerts ORDER BY at DESC LIMIT 1').get() ?? null, schedules: db.prepare("SELECT COUNT(*) n FROM schedules WHERE status='active'").get().n });

  const condition = { type: 'object', properties: { op: { type: 'string', enum: ['>', '<', 'crosses', 'moves_pct'] }, value: { type: 'number' } }, required: ['op', 'value'], additionalProperties: false };
  const schema = (props, required = []) => ({ type: 'object', properties: props, required, additionalProperties: false });
  const tools = () => [
    { name: 'create_watch', description: `Watch one measurement on a cadence and alert when a condition turns true (op >, <, crosses, or moves_pct from the first value). Kinds: ${Object.entries(WATCH_KINDS).map(([k, v]) => `${k} (${v})`).join('; ')}. The first value is read before saving. Only when the person asks to watch or be alerted.`,
      inputSchema: schema({ name: { type: 'string', maxLength: 80 }, kind: { type: 'string', enum: Object.keys(WATCH_KINDS) }, condition, every_minutes: { type: 'integer', minimum: 5, maximum: 1440 }, asset: { type: 'string', maxLength: 32 }, series_kind: { type: 'string', enum: ['crypto', 'perp', 'equity', 'fx', 'rate'] }, coin: { type: 'string', maxLength: 32 }, ticker: { type: 'string', maxLength: 80 }, token_id: { type: 'string', pattern: '^[0-9]{10,100}$' }, rule: { type: 'array', maxItems: 2 } }, ['name', 'kind', 'condition']), handler: createWatch },
    { name: 'list_watches', description: 'List watches with their last value, whether the condition holds, alert counts, active schedules and unseen alerts.', inputSchema: schema({ include_stopped: { type: 'boolean' } }), handler: listWatches },
    { name: 'watch_status', description: 'Show one watch: its samples over time (a forward record), errors, gaps while the workspace was down, and the alert count.', inputSchema: schema({ id: { type: 'string', maxLength: 64 }, samples: { type: 'integer', minimum: 1, maximum: 500 } }, ['id']), handler: watchStatus },
    { name: 'alert_history', description: 'List alerts (all watches, or one) newest first, and mark them seen.', inputSchema: schema({ id: { type: 'string', maxLength: 64 }, limit: { type: 'integer', minimum: 1, maximum: 200 } }), handler: alertHistory },
    { name: 'stop_watch', description: 'Stop a watch by id; its samples and alerts are kept. Only when asked.', inputSchema: schema({ id: { type: 'string', maxLength: 64 } }, ['id']), handler: stopWatch },
    { name: 'schedule_run', description: 'Run one read-only research tool (with its arguments) on a cadence, from every 15 minutes to weekly, each run a background job with a result summary. Only when the person asks for a recurring run.', inputSchema: schema({ tool: { type: 'string', maxLength: 64 }, args: { type: 'object' }, every_minutes: { type: 'integer', minimum: 15, maximum: 10080 }, label: { type: 'string', maxLength: 120 } }, ['tool']), handler: scheduleRun },
    { name: 'stop_schedule', description: 'Stop a scheduled run by id. Only when asked.', inputSchema: schema({ id: { type: 'string', maxLength: 64 } }, ['id']), handler: stopSchedule },
  ];
  return { tools, tick, start, summary, createWatch, watchStatus, alertHistory, listWatches, scheduleRun, close: () => { if (timer) clearInterval(timer); db.close(); } };
}
