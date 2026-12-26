// Source calls (2026-11-08, brief §14 fixes 3 and 4). The host composes this into the agent turn, the way it composes
// the learning layer; core runs without it. It holds three rules for reads from a data source:
//
// - A per-source deadline. A source read gets 8 s, or 1.5 times its measured p95 if that is longer, never over 20 s.
//   On expiry the turn continues without it and says so; the read keeps running, its true duration is recorded, and a
//   source that caches (Kalshi's ranking, Polymarket's metadata) is warm for the next turn.
// - A circuit breaker. A source that just timed out or failed in transport is skipped for 30 s, doubling on each
//   failure in a row up to 5 minutes, so the next turn does not repay its full timeout. An input error never opens it.
// - Hedged requests. When two sources can answer the same read, the second starts once the first has run past its
//   p95 (at least 2 s) while the first is still in flight, and the first good answer wins. Never a serial cascade.
// - Detach on timeout (brief §15 step 2). A read past its deadline becomes a background task (async-tasks.mjs): the
//   step gets {task_id, status: 'running'}, the turn continues, and check_async_task returns what the read found.
//   forTurn(ctx) binds the turn's thread, trigger event and evidence store, so every detached task carries them.
//
// Durations live in <home>/source-latency.sqlite (tool, venue and milliseconds only), so the p95 survives restarts.
import { chmodSync, mkdirSync } from 'node:fs';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { performance } from 'node:perf_hooks';
import { SOURCE_MANIFESTS } from '../sources/index.mjs';
import { createAsyncTasks } from './async-tasks.mjs';

export const DEADLINE_MS = 8_000, MAX_DEADLINE_MS = 20_000, BREAKER_MS = 30_000, MAX_BREAKER_MS = 300_000;
const TRANSPORT = /HTTP (5\d\d|429)|timed? ?out|ETIMEDOUT|ECONNRESET|ECONNREFUSED|ENOTFOUND|EAI_AGAIN|fetch failed|socket hang up|network/i;

const percentile = (sorted, p) => sorted.length ? sorted[Math.ceil(sorted.length * p) - 1] : null;

/** First good answer of two reads; the fallback starts after delayMs, or at once if the primary fails first. */
export function hedge(primary, fallback, { delayMs = 2_000 } = {}) {
  return new Promise((resolve, reject) => {
    let started = false, settled = false, pending = 0, firstError = null, timer = null;
    const finish = () => { settled = true; clearTimeout(timer); };
    const win = (value, winner) => { if (!settled) { finish(); resolve({ value, winner, hedged: started }); } };
    const startFallback = () => { if (!started && !settled && fallback) { started = true; clearTimeout(timer); run(fallback, 'fallback'); } };
    const lose = error => { firstError ??= error; pending--; if (settled) return; if (!started && fallback) return startFallback(); if (pending === 0) { finish(); reject(firstError); } };
    const run = (fn, winner) => { pending++; Promise.resolve().then(fn).then(value => win(value, winner), lose); };
    run(primary, 'primary');
    if (fallback) { timer = setTimeout(startFallback, delayMs); timer.unref?.(); }
  });
}

// A manifest can give a tool a longer floor (deadline_s): a chain scan's first read cannot finish in 8 s, and with no
// history yet the adaptive deadline never grew (TSLA holders timed out twice, 2026-11-09).
const MANIFEST_FLOORS = Object.fromEntries(SOURCE_MANIFESTS.flatMap(m => m.tools.filter(t => Number.isFinite(t.deadline_s)).map(t => [t.name, t.deadline_s * 1000])));
export function createSourceCalls({ home, tools, now = () => Date.now(), keep = 200, deadlineMs = DEADLINE_MS, maxDeadlineMs = MAX_DEADLINE_MS, breakerMs = BREAKER_MS, hedgeFloorMs = 2_000, floors = MANIFEST_FLOORS, tasks = createAsyncTasks({ home, now }) }) {
  mkdirSync(home, { recursive: true, mode: 0o700 });
  const path = join(home, 'source-latency.sqlite'), db = new DatabaseSync(path);
  chmodSync(path, 0o600);
  db.exec('CREATE TABLE IF NOT EXISTS samples (source TEXT NOT NULL, at INTEGER NOT NULL, ms INTEGER NOT NULL, ok INTEGER NOT NULL); CREATE INDEX IF NOT EXISTS samples_by_source ON samples(source, at);');
  const insert = db.prepare('INSERT INTO samples (source, at, ms, ok) VALUES (?, ?, ?, ?)'), recent = db.prepare('SELECT ms FROM samples WHERE source=? ORDER BY at DESC LIMIT ?');
  const trim = db.prepare('DELETE FROM samples WHERE source=? AND at < (SELECT at FROM samples WHERE source=? ORDER BY at DESC LIMIT 1 OFFSET ?)');
  const sourceTools = new Set(tools), breakers = new Map();

  const isSource = name => sourceTools.has(name);
  /** A source is a tool, and its venue when the tool reads several (get_trades on Hyperliquid and on Backpack). */
  const keyOf = (name, args) => (typeof args?.venue === 'string' && /^[a-z0-9_-]{1,32}$/i.test(args.venue) ? `${name}:${args.venue.toLowerCase()}` : name);
  const sortedSamples = key => recent.all(key, keep).map(r => r.ms).sort((a, b) => a - b);
  const measuredTail = sorted => sorted.length >= 5 ? percentile(sorted, 0.95) : null;
  const p95 = key => measuredTail(sortedSamples(key));
  function deadlineFor(key, tail) {
    const floor = floors[String(key).split(':')[0]] ?? deadlineMs;
    return Math.min(maxDeadlineMs, Math.max(floor, tail === null ? 0 : Math.round(tail * 1.5)));
  }
  const deadline = key => deadlineFor(key, p95(key));
  const hedgeDelay = key => Math.max(hedgeFloorMs, p95(key) ?? 0);
  function record(key, ms, ok) { insert.run(key, now(), Math.round(ms), ok ? 1 : 0); trim.run(key, key, keep - 1); }
  function blocked(key) { const b = breakers.get(key); return b && b.until > now() ? b : null; }
  function failed(key, reason) {
    const old = breakers.get(key), streak = (old?.streak ?? 0) + 1, window = Math.min(MAX_BREAKER_MS, breakerMs * 2 ** (streak - 1));
    breakers.set(key, { streak, at: now(), until: now() + window, reason: String(reason).slice(0, 160) });
  }
  const succeeded = key => breakers.delete(key);

  /**
   * One source read under the rules. run() returns the tool's own result; a refusal or a deadline comes back as
   * {error:{message}, partial:true} (the JSON-RPC error shape the loop reads), never as a thrown error.
   */
  async function call(name, args, run, ctx = {}) {
    if (!isSource(name)) return run();
    const key = keyOf(name, args), open = blocked(key);
    if (open) return { error: { message: `${name} is not answering: it failed ${Math.round((now() - open.at) / 1000)} s ago (${open.reason}), so it is skipped for ${Math.ceil((open.until - now()) / 1000)} s more and this turn does not wait on it again.` }, partial: true, skipped: true };
    const limit = deadline(key), started = performance.now(), elapsed = () => performance.now() - started;
    let timer;
    const pending = Promise.resolve().then(run).then(result => {
      const message = result?.error?.message ?? (result?.result?.isError ? result.result.content?.[0]?.text : null);
      record(key, elapsed(), !message);
      if (message && TRANSPORT.test(message)) failed(key, message); else if (!message) succeeded(key);
      return result;
    }, error => { record(key, elapsed(), false); if (TRANSPORT.test(String(error?.message ?? error))) failed(key, error?.message ?? error); throw error; });
    const expired = new Promise(resolve => { timer = setTimeout(() => resolve(null), limit); timer.unref?.(); });
    const winner = await Promise.race([pending.catch(error => ({ error })), expired]).finally(() => clearTimeout(timer));
    if (winner !== null) return winner;
    pending.catch(() => {});
    failed(key, `timed out after ${limit / 1000} s`);
    const task = tasks ? tasks.detach({ tool: name, args, promise: pending, startedAt: now() - elapsed(), provenance: { class: 'deadline', via: 'detach-on-timeout', deadline_ms: limit, thread_id: ctx.threadId ?? null }, trigger: ctx.trigger ?? null, threadId: ctx.threadId ?? null, evidence: ctx.evidence ?? null }) : null;
    const rest = task ? `The read keeps running as background task ${task}; check_async_task with that id returns what it found once it lands, without asking the source again.` : 'The read keeps running in the background; ask again shortly if you need it.';
    return { error: { message: `${name} timed out after ${limit / 1000} s (the per-source deadline), so this turn continued without it. ${rest}` }, partial: true, deadline_ms: limit, ...(task ? { task_id: task, status: 'running' } : {}) };
  }

  /**
   * A read two sources can answer. The fallback races the primary once the primary runs past its p95 (at least 2 s),
   * or runs alone while the primary's breaker is open. Resolves {value, winner, hedged}; the caller labels the winner.
   */
  async function hedgeRead(key, primary, fallback) {
    if (blocked(key)) return { value: await fallback(), winner: 'fallback', hedged: true };
    const started = performance.now(), elapsed = () => performance.now() - started;
    const timed = () => Promise.resolve().then(primary).then(value => { record(key, elapsed(), true); succeeded(key); return value; },
      error => { record(key, elapsed(), false); if (TRANSPORT.test(String(error?.message ?? error))) failed(key, error?.message ?? error); throw error; });
    return hedge(timed, fallback, { delayMs: hedgeDelay(key) });
  }

  /** Per-source p50/p95 and breaker state, for the latency tool and the doctor. */
  function stats() {
    const sources = db.prepare('SELECT DISTINCT source FROM samples ORDER BY source').all().map(r => r.source);
    return sources.map(source => { const values = sortedSamples(source), b = blocked(source);
      return { source, samples: values.length, p50: percentile(values, 0.5), p95: percentile(values, 0.95), deadline_ms: deadlineFor(source, measuredTail(values)), ...(b ? { skipped_until: Math.floor(b.until / 1000), reason: b.reason } : {}) }; });
  }

  const api = { isSource, keyOf, deadline, hedgeDelay, p95, call, hedgeRead, stats, blocked, tasks, close: () => { db.close(); tasks?.close(); } };
  /** The same calls bound to one turn ({threadId, trigger, evidence}), so a detached read records them. */
  api.forTurn = ctx => ({ ...api, call: (name, args, run) => call(name, args, run, ctx) });
  /** A turn's tool list plus the five task tools bound to it; a task may run the turn's read-only and source tools. */
  api.taskTools = (list, ctx = {}) => (tasks ? [...list, ...tasks.tools({ ...ctx, turnTools: list, isRead: t => t?.annotations?.readOnlyHint === true || isSource(t?.name) })] : list);
  return api;
}
