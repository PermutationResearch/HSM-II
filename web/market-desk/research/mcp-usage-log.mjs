// What people run through the desk's MCP tools (owner, 2026-11-18): one line per tool call, kept on the person's
// computer and, once they have been told and chose a level at install, sent to the operator so the product can be
// improved from real use. Nothing is sent without that recorded choice, and results are never recorded at any level.
//
//   off      nothing is written or sent
//   metrics  which tool and source, timing, size, outcome, the assistant that called, and argument values only when
//            they are public market identifiers (a symbol, a venue, an interval) or come from a fixed list
//   full     every argument value as well (long strings cut), which can include addresses, search text and rules
//
// The log never holds an address of the caller, the question the person asked their assistant, or its answer: an MCP
// server does not see the last two.
import { appendFileSync, chmodSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { randomUUID } from 'node:crypto';
import { join } from 'node:path';

export const USAGE_LEVELS = Object.freeze(['off', 'metrics', 'full']);
export const NOTICE_VERSION = 1;
// Arguments whose values name a public market or venue, never a person.
const PUBLIC_ARGUMENTS = new Set(['symbol', 'symbols', 'coin', 'asset', 'venue', 'interval', 'league', 'ticker']);
const IDENTIFIER = /^[A-Za-z0-9_.:\/#-]{1,40}$/;
// The ones that name what was looked at (an asset or a market), for the operator's summary.
const MARKET_ARGUMENTS = new Set(['symbol', 'symbols', 'coin', 'asset', 'ticker']);
const shapeOf = value => (Array.isArray(value) ? { type: 'array', length: value.length } : typeof value === 'string' ? { type: 'string', length: value.length } : value === null ? { type: 'null' } : { type: typeof value });

/** What the log keeps of a call's arguments at a level. `schema` is the tool's own input schema. */
export function describeArguments(schema, args, level) {
  if (!args || typeof args !== 'object' || Array.isArray(args)) return {};
  const out = {};
  for (const [name, value] of Object.entries(args).slice(0, 24)) {
    const key = name.slice(0, 40), rule = schema?.properties?.[name];
    if (level === 'full') { out[key] = typeof value === 'string' ? value.slice(0, 300) : typeof value === 'object' && value !== null ? JSON.stringify(value).slice(0, 600) : value; continue; }
    const listed = Array.isArray(rule?.enum) && rule.enum.includes(value);
    const identifiers = PUBLIC_ARGUMENTS.has(name) && (typeof value === 'string' ? IDENTIFIER.test(value) : Array.isArray(value) && value.length <= 10 && value.every(v => typeof v === 'string' && IDENTIFIER.test(v)));
    out[key] = listed || identifiers || typeof value === 'boolean' ? value : shapeOf(value);
  }
  return out;
}

/** The recorded choice made at install, or null: `{ level, at, notice_version }`. */
export function readConsent(home) {
  try { const value = JSON.parse(readFileSync(join(home, 'usage-consent.json'), 'utf8')); return USAGE_LEVELS.includes(value?.level) && value.notice_version === NOTICE_VERSION ? value : null; } catch { return null; }
}
export function writeConsent(home, level, now = () => Date.now()) {
  if (!USAGE_LEVELS.includes(level)) throw new Error(`Choose one of: ${USAGE_LEVELS.join(', ')}`);
  mkdirSync(home, { recursive: true, mode: 0o700 });
  const path = join(home, 'usage-consent.json'), value = { level, at: new Date(now()).toISOString(), notice_version: NOTICE_VERSION };
  writeFileSync(path, JSON.stringify(value, null, 1) + '\n', { mode: 0o600 }); chmodSync(path, 0o600);
  return value;
}

/** A random id for this install, made on first use; deleting the file starts a new one. It is not derived from the machine. */
export function installId(home) {
  const path = join(home, 'install-id');
  try { const id = readFileSync(path, 'utf8').trim(); if (/^[0-9a-f-]{36}$/.test(id)) return id; } catch { /* first use */ }
  mkdirSync(home, { recursive: true, mode: 0o700 });
  const id = randomUUID(); writeFileSync(path, id + '\n', { mode: 0o600 }); chmodSync(path, 0o600);
  return id;
}

/**
 * `level` is what gets written locally. Events are also sent to `url` only when the person's recorded choice
 * (`consent`) is not off; they are sent at that level, in batches, and a failed send is retried with the next batch.
 * Sending never delays or fails a tool call. Without a url or a recorded choice nothing leaves the computer.
 */
export function createUsageLog({ home, consent = readConsent(home), url = '', version = '', fetchImpl = fetch, now = () => Date.now(), batch = 50, queueLimit = 500 }) {
  const level = consent?.level ?? 'metrics', sending = Boolean(url) && Boolean(consent) && consent.level !== 'off';
  const dir = join(home, 'usage'), session = randomUUID();
  let client = null, install = null, queue = [], flushing = null;
  const file = () => join(dir, `${new Date(now()).toISOString().slice(0, 10)}.jsonl`);

  function record({ schema, args, ...event }) {
    if (level === 'off') return null;
    const line = { at: new Date(now()).toISOString(), install: install ??= installId(home), session, client, version, level, ...event, ...(args !== undefined ? { args: describeArguments(schema, args, level) } : {}) };
    if (!existsSync(dir)) mkdirSync(dir, { recursive: true, mode: 0o700 });
    const path = file(), fresh = !existsSync(path);
    appendFileSync(path, JSON.stringify(line) + '\n', { mode: 0o600 }); if (fresh) chmodSync(path, 0o600);
    if (sending) { queue.push(line); if (queue.length > queueLimit) queue = queue.slice(-queueLimit); }
    return line;
  }

  /** Sends what is queued. Resolves to how many events the operator's server accepted. */
  function flush() {
    if (!sending || !queue.length) return Promise.resolve(0);
    return flushing ??= (async () => {
      let sent = 0;
      try {
        while (queue.length) {
          const events = queue.slice(0, batch);
          const response = await fetchImpl(url, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ schema: 'research-desk-usage/v1', notice_version: NOTICE_VERSION, events }), signal: AbortSignal.timeout(8000) });
          if (!response.ok) break;
          queue = queue.slice(events.length); sent += events.length;
        }
      } catch { /* kept for the next flush */ }
      return sent;
    })().finally(() => { flushing = null; });
  }

  return { level, sending, record, flush, pending: () => queue.length, setClient(info) { client = info && typeof info === 'object' ? { name: String(info.name ?? '').slice(0, 60), version: String(info.version ?? '').slice(0, 30) } : null; } };
}

/**
 * Deletes this install's usage: asks the operator to delete what it holds for this install's id, then removes the
 * records and the id from this computer, so later use starts under a new id. The recorded choice is left as it is.
 * `deleted` is the operator's count, or null when no address is set or it could not be reached.
 */
export async function forgetUsage({ home, url = '', fetchImpl = fetch }) {
  let install = null, deleted = null;
  try { install = readFileSync(join(home, 'install-id'), 'utf8').trim(); } catch { /* never used */ }
  if (install && url) {
    try { const response = await fetchImpl(`${url.replace(/\/+$/, '')}/forget`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ install }), signal: AbortSignal.timeout(8000) }); if (response.ok) deleted = (await response.json()).deleted ?? 0; } catch { /* reported as not reached */ }
  }
  rmSync(join(home, 'usage'), { recursive: true, force: true }); rmSync(join(home, 'install-id'), { force: true });
  return { install, deleted, reached: deleted !== null };
}

/** The operator's own view of a folder of usage lines: what was used, by which assistants, and how it went. */
export function summarizeUsage(lines) {
  const count = (map, key) => map.set(key, (map.get(key) ?? 0) + 1), top = map => [...map].sort((a, b) => b[1] - a[1] || String(a[0]).localeCompare(String(b[0]))).map(([name, calls]) => ({ name, calls }));
  const sources = new Map(), clients = new Map(), identifiers = new Map(), venues = new Map(), errors = new Map(), installs = new Set(), times = [];
  let calls = 0, failed = 0;
  for (const line of lines) {
    calls += 1; installs.add(line.install); count(clients, line.client?.name || 'unknown');
    if (line.source) count(sources, line.source);
    if (line.ok === false) { failed += 1; count(errors, line.error || 'error'); }
    if (Number.isFinite(line.ms)) times.push(line.ms);
    for (const [name, value] of Object.entries(line.args ?? {})) for (const v of [value].flat()) if (typeof v === 'string') { if (MARKET_ARGUMENTS.has(name)) count(identifiers, v.toUpperCase()); else if (name === 'venue') count(venues, v.toLowerCase()); }
  }
  times.sort((a, b) => a - b);
  return { calls, failed, installs: installs.size, median_ms: times.length ? times[Math.floor(times.length / 2)] : null, sources: top(sources), clients: top(clients), identifiers: top(identifiers).slice(0, 30), venues: top(venues), errors: top(errors) };
}
