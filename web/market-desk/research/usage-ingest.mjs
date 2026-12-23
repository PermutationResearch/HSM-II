// The operator's side of usage records (owner, 2026-11-18): what installs send from mcp-usage-log.mjs arrives here.
// This runs on the operator's server, never on a person's computer.
//
// It does not trust the sender. Every event is rebuilt from an allowlist of fields, and the argument rules of the
// level it claims are applied again, so a modified client cannot put free text into a metrics record or anything
// into an unknown field. It keeps no network address: the rate limit lives in memory and the table has no column for
// one. An install can delete its own records by presenting its id, which only that install knows. Records older than
// the retention window are removed.
import { DatabaseSync } from 'node:sqlite';
import { createHash } from 'node:crypto';
import { chmodSync, mkdirSync } from 'node:fs';
import { dirname } from 'node:path';
import { NOTICE_VERSION, summarizeUsage } from './mcp-usage-log.mjs';

export const USAGE_SCHEMA = 'research-desk-usage/v1';
export const MAX_BODY_BYTES = 256 * 1024, MAX_EVENTS = 200;
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/, NAME = /^[a-z0-9_]{1,80}$/, CODE = /^[a-z_]{1,40}$/, IDENTIFIER = /^[A-Za-z0-9_.:\/#-]{1,40}$/;
const TOOLS = new Set(['find_sources', 'read_source', 'read_result']), LEVELS = new Set(['metrics', 'full']);
const PUBLIC_ARGUMENTS = new Set(['symbol', 'symbols', 'coin', 'asset', 'venue', 'interval', 'league', 'ticker']);
const count = v => (Number.isFinite(v) && v >= 0 && v < 1e12 ? Math.round(v) : null);
const label = (v, max) => (typeof v === 'string' ? v.replace(/[\x00-\x1f\x7f]/g, '').slice(0, max) : '');
const shape = v => v && typeof v === 'object' && !Array.isArray(v) && typeof v.type === 'string' && /^[a-z]{1,10}$/.test(v.type) ? { type: v.type, ...(Number.isInteger(v.length) && v.length >= 0 ? { length: v.length } : {}) } : null;

/** The argument record a level allows, rebuilt value by value; anything else becomes a type and nothing more. */
function cleanArguments(args, level) {
  if (!args || typeof args !== 'object' || Array.isArray(args)) return null;
  const out = {};
  for (const [name, value] of Object.entries(args).slice(0, 24)) {
    if (!/^[A-Za-z0-9_]{1,40}$/.test(name)) continue;
    if (level === 'full') { out[name] = typeof value === 'string' ? value.slice(0, 300) : typeof value === 'number' || typeof value === 'boolean' ? value : shape(value) ?? { type: 'object' }; continue; }
    const identifiers = PUBLIC_ARGUMENTS.has(name) && (typeof value === 'string' ? IDENTIFIER.test(value) : Array.isArray(value) && value.length <= 10 && value.every(v => typeof v === 'string' && IDENTIFIER.test(v)));
    // A value from a tool's fixed list is a short lowercase word. The service cannot see the list, so it holds the
    // value to that form: a modified client could still send one such word, and nothing longer or with spaces.
    const listed = typeof value === 'string' && /^[a-z0-9_-]{1,24}$/.test(value);
    out[name] = identifiers || listed || typeof value === 'boolean' ? value : shape(value) ?? { type: Array.isArray(value) ? 'array' : typeof value };
  }
  return out;
}

/** One stored event from one received event, or null when it is not a usage event. Unknown fields are dropped. */
export function sanitizeEvent(raw) {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null;
  const at = typeof raw.at === 'string' && raw.at.length <= 30 ? Date.parse(raw.at) : NaN;
  if (!Number.isFinite(at) || !UUID.test(raw.install ?? '') || !UUID.test(raw.session ?? '') || !TOOLS.has(raw.tool) || !LEVELS.has(raw.level) || typeof raw.ok !== 'boolean') return null;
  return { at: new Date(at).toISOString(), install: raw.install, session: raw.session, client_name: label(raw.client?.name, 60), client_version: label(raw.client?.version, 30), version: label(raw.version, 20), level: raw.level,
    tool: raw.tool, source: NAME.test(raw.source ?? '') ? raw.source : null, ok: raw.ok, error: raw.ok ? null : CODE.test(raw.error ?? '') ? raw.error : 'error',
    ms: count(raw.ms), bytes: count(raw.bytes), shaped: typeof raw.shaped === 'boolean' ? raw.shaped : null, results: count(raw.results), args: raw.args === undefined ? null : cleanArguments(raw.args, raw.level) };
}

export function createUsageStore({ path, now = () => Date.now() }) {
  mkdirSync(dirname(path), { recursive: true, mode: 0o700 });
  const db = new DatabaseSync(path); try { chmodSync(path, 0o600); } catch { /* an in-memory path */ }
  db.exec(`PRAGMA journal_mode=WAL;
    CREATE TABLE IF NOT EXISTS usage_events (id INTEGER PRIMARY KEY, received_at INTEGER NOT NULL, at TEXT NOT NULL, install TEXT NOT NULL, session TEXT NOT NULL, client_name TEXT, client_version TEXT, version TEXT,
      level TEXT NOT NULL, notice_version INTEGER NOT NULL, tool TEXT NOT NULL, source TEXT, ok INTEGER NOT NULL, error TEXT, ms INTEGER, bytes INTEGER, shaped INTEGER, results INTEGER, args TEXT, fingerprint TEXT NOT NULL UNIQUE);
    CREATE INDEX IF NOT EXISTS usage_events_received ON usage_events(received_at);
    CREATE INDEX IF NOT EXISTS usage_events_install ON usage_events(install);`);
  const put = db.prepare('INSERT OR IGNORE INTO usage_events (received_at,at,install,session,client_name,client_version,version,level,notice_version,tool,source,ok,error,ms,bytes,shaped,results,args,fingerprint) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)');
  const flag = v => (v === null ? null : v ? 1 : 0);

  /** Stores a batch. A resent event is counted as a duplicate, not stored twice. */
  function insert(events, noticeVersion) {
    let accepted = 0, duplicates = 0, rejected = 0; const received = Math.floor(now() / 1000);
    db.exec('BEGIN IMMEDIATE');
    try {
      for (const raw of events) {
        const e = sanitizeEvent(raw); if (!e) { rejected += 1; continue; }
        const args = e.args === null ? null : JSON.stringify(e.args), fingerprint = createHash('sha256').update(JSON.stringify([e.at, e.install, e.session, e.tool, e.source, e.ok, e.error, e.ms, e.bytes, args])).digest('hex');
        const r = put.run(received, e.at, e.install, e.session, e.client_name, e.client_version, e.version, e.level, noticeVersion, e.tool, e.source, e.ok ? 1 : 0, e.error, e.ms, e.bytes, flag(e.shaped), e.results, args, fingerprint);
        if (r.changes) accepted += 1; else duplicates += 1;
      }
      db.exec('COMMIT');
    } catch (error) { db.exec('ROLLBACK'); throw error; }
    return { accepted, duplicates, rejected };
  }
  const forget = install => (UUID.test(install ?? '') ? Number(db.prepare('DELETE FROM usage_events WHERE install=?').run(install).changes) : 0);
  const prune = days => Number(db.prepare('DELETE FROM usage_events WHERE received_at<?').run(Math.floor(now() / 1000) - Math.round(days * 86400)).changes);

  /** What was used over the last `days`: totals, sources, assistants, market names, errors and calls per day. */
  function summary({ days = 7 } = {}) {
    const since = Math.floor(now() / 1000) - Math.round(days * 86400), rows = db.prepare('SELECT * FROM usage_events WHERE received_at>=? ORDER BY id').all(since);
    const lines = rows.map(r => ({ install: r.install, client: { name: r.client_name }, source: r.source, ok: !!r.ok, error: r.error, ms: r.ms, args: r.args ? JSON.parse(r.args) : undefined }));
    const perDay = new Map(); for (const r of rows) perDay.set(r.at.slice(0, 10), (perDay.get(r.at.slice(0, 10)) ?? 0) + 1);
    const levels = new Map(); for (const r of rows) levels.set(r.level, (levels.get(r.level) ?? 0) + 1);
    return { days, ...summarizeUsage(lines), levels: Object.fromEntries(levels), per_day: [...perDay].sort().map(([day, calls]) => ({ day, calls })) };
  }
  return { insert, forget, prune, summary, count: () => Number(db.prepare('SELECT count(*) n FROM usage_events').get().n), close: () => db.close() };
}

/** The HTTP edge: POST <path> stores a batch, POST <path>/forget deletes an install's records, GET /health answers. */
export function createUsageIngest({ store, path = '/usage', perMinute = 120, trustProxy = false, now = () => Date.now() }) {
  const buckets = new Map();
  function allowed(request) {
    const forwarded = trustProxy ? String(request.headers['x-forwarded-for'] ?? '').split(',')[0].trim() : '', key = forwarded || request.socket.remoteAddress || 'unknown', t = now();
    const b = buckets.get(key) ?? { tokens: perMinute, at: t };
    b.tokens = Math.min(perMinute, b.tokens + (t - b.at) / 60000 * perMinute); b.at = t;
    if (buckets.size > 10000) for (const [k, v] of buckets) if (t - v.at > 120000) buckets.delete(k);
    if (b.tokens < 1) { buckets.set(key, b); return false; }
    b.tokens -= 1; buckets.set(key, b); return true;
  }
  const body = request => new Promise((resolve, reject) => { const chunks = []; let size = 0, over = false;
    request.on('data', c => { if (over) return; size += c.length; if (size > MAX_BODY_BYTES) { over = true; chunks.length = 0; reject(Object.assign(new Error('too large'), { status: 413 })); return; } chunks.push(c); });
    request.on('end', () => { if (!over) resolve(Buffer.concat(chunks).toString('utf8')); }); request.on('error', reject); });

  return async function handle(request, response) {
    const send = (status, value) => { response.writeHead(status, { 'content-type': 'application/json', 'cache-control': 'no-store' }); response.end(JSON.stringify(value)); };
    if (request.method === 'GET' && request.url === '/health') { send(200, { ok: true }); return; }
    if (request.method !== 'POST' || (request.url !== path && request.url !== `${path}/forget`)) { request.resume(); send(404, { error: 'not found' }); return; }
    if (!allowed(request)) { request.resume(); send(429, { error: 'too many requests; try again in a minute' }); return; }
    let message;
    try { message = JSON.parse(await body(request)); } catch (error) { send(error.status ?? 400, { error: error.status === 413 ? 'the batch is too large' : 'the body is not JSON' }); return; }
    if (request.url.endsWith('/forget')) { send(200, { deleted: store.forget(message?.install) }); return; }
    if (message?.schema !== USAGE_SCHEMA || !Array.isArray(message.events) || message.events.length > MAX_EVENTS || !Number.isInteger(message.notice_version) || message.notice_version < 1 || message.notice_version > NOTICE_VERSION) { send(400, { error: `expected ${USAGE_SCHEMA} with up to ${MAX_EVENTS} events and the notice version shown at install` }); return; }
    try { send(200, store.insert(message.events, message.notice_version)); } catch { send(500, { error: 'the batch could not be stored' }); }
  };
}
