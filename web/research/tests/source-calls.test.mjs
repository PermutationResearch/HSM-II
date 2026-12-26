// Source calls (latency/source-calls.mjs, brief §14 fixes 3 and 4): a source read under a deadline set from its
// measured p95, a circuit breaker that only transport failures open, and hedged reads where the first good answer wins.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, statSync } from 'node:fs';
import { DatabaseSync } from 'node:sqlite';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createSourceCalls, hedge } from '../latency/source-calls.mjs';

const wait = (ms, value) => new Promise(resolve => setTimeout(() => resolve(value), ms));
const ok = (data = { kind: 'x' }) => ({ result: { structuredContent: data } });
function fixture(t, options = {}) {
  const home = mkdtempSync(join(tmpdir(), 'source-calls-')); t.after(() => rmSync(home, { recursive: true, force: true }));
  let clock = 1_000_000;
  const calls = createSourceCalls({ home, tools: ['search_polymarket', 'get_trades'], now: () => clock, deadlineMs: 40, maxDeadlineMs: 400, breakerMs: 1_000, ...options });
  t.after(() => calls.close());
  return { home, calls, advance: ms => { clock += ms; } };
}

test('a source read past its deadline returns a partial error at once and keeps running', async t => {
  const { calls } = fixture(t);let finished = false;
  const started = Date.now(), result = await calls.call('search_polymarket', { query: 'btc' }, () => wait(150).then(() => { finished = true; return ok(); }));
  assert.ok(Date.now() - started < 120, 'the turn is not held past the deadline');
  assert.equal(result.partial, true);
  assert.match(result.error.message, /search_polymarket timed out after 0.04 s \(the per-source deadline\)/);
  await wait(160);assert.equal(finished, true, 'the read itself is not cancelled');
});

test('the deadline grows to 1.5 times the measured p95 once a source has five reads', async t => {
  const { calls } = fixture(t);
  assert.equal(calls.deadline('search_polymarket'), 40, 'the default with no history');
  for (let i = 0; i < 5; i++) assert.equal((await calls.call('search_polymarket', {}, () => wait(35, ok()))).partial, undefined);
  assert.ok(calls.deadline('search_polymarket') >= 50, `deadline ${calls.deadline('search_polymarket')} follows p95`);
  const slowButNormal = await calls.call('search_polymarket', {}, () => wait(46, ok()));
  assert.equal(slowButNormal.result?.structuredContent.kind, 'x', 'a read inside its usual tail is not cut');
});

test('stats displays small samples but only adapts deadlines from five readings', t => {
  const { home, calls } = fixture(t, { floors: { get_trades: 90 } });
  const db = new DatabaseSync(join(home, 'source-latency.sqlite'));
  t.after(() => db.close());
  const add = db.prepare('INSERT INTO samples (source, at, ms, ok) VALUES (?, ?, ?, 1)');
  const key = 'get_trades:one';
  assert.deepEqual(calls.stats(), []);
  assert.equal(calls.deadline(key), 90);
  add.run(key, 1, 100);
  assert.deepEqual(calls.stats(), [{ source: key, samples: 1, p50: 100, p95: 100, deadline_ms: 90 }]);
  for (const at of [2, 3, 4]) add.run(key, at, 20);
  assert.deepEqual(calls.stats(), [{ source: key, samples: 4, p50: 20, p95: 100, deadline_ms: 90 }]);
  add.run(key, 5, 20);
  assert.equal(calls.stats()[0].deadline_ms, 150);
  add.run(key, 6, 300);
  for (let i = 1; i <= 5; i++) add.run('get_trades:two', i, 10);
  const rows = calls.stats();
  assert.deepEqual(rows.map(r => r.deadline_ms), [400, 90]);
  assert.deepEqual(rows.map(r => r.source).map(calls.deadline), [400, 90]);
});

test('the p95 survives a restart', async t => {
  const { home, calls } = fixture(t);
  for (let i = 0; i < 5; i++) await calls.call('search_polymarket', {}, () => wait(35, ok()));
  const again = createSourceCalls({ home, tools: ['search_polymarket'], deadlineMs: 40, maxDeadlineMs: 400 }); t.after(() => again.close());
  assert.ok(again.deadline('search_polymarket') >= 50);
  assert.equal(statSync(join(home, 'source-latency.sqlite')).mode & 0o777, 0o600);
});

test('a transport failure opens the breaker; the next call is skipped without running, then retried after the window', async t => {
  const { calls, advance } = fixture(t);let runs = 0;
  const failing = () => { runs++; return { error: { message: 'Provider returned HTTP 503' } }; };
  await calls.call('search_polymarket', {}, failing);
  const skipped = await calls.call('search_polymarket', {}, failing);
  assert.equal(runs, 1, 'a skipped source is not called');
  assert.equal(skipped.skipped, true);assert.match(skipped.error.message, /is not answering: it failed 0 s ago \(Provider returned HTTP 503\)/);
  advance(1_001);await calls.call('search_polymarket', {}, failing);assert.equal(runs, 2, 'half-open after the window');
  advance(1_001);await calls.call('search_polymarket', {}, failing);assert.equal(runs, 2, 'a second failure in a row doubles the window');
  advance(1_000);await calls.call('search_polymarket', {}, () => { runs++; return ok(); });assert.equal(runs, 3);
  await calls.call('search_polymarket', {}, () => { runs++; return ok(); });assert.equal(runs, 4, 'a success closes it');
});

test('a timeout opens the breaker too, and an input error never does', async t => {
  const { calls } = fixture(t);let runs = 0;
  await calls.call('search_polymarket', {}, () => wait(100, ok()));
  const after = await calls.call('search_polymarket', {}, () => { runs++; return ok(); });
  assert.equal(runs, 0);assert.equal(after.skipped, true);
  const input = () => { runs++; return { result: { isError: true, content: [{ text: 'Use a numeric Polymarket outcome token ID' }] } }; };
  await calls.call('get_trades', { venue: 'okx' }, input);await calls.call('get_trades', { venue: 'okx' }, input);
  assert.equal(runs, 2, 'the caller\'s mistake is not the source\'s failure');
});

test('venues of one tool are separate sources, and a tool that is not a source is untouched', async t => {
  const { calls } = fixture(t);
  await calls.call('get_trades', { venue: 'backpack' }, () => ({ error: { message: 'fetch failed' } }));
  assert.equal((await calls.call('get_trades', { venue: 'backpack' }, ok)).skipped, true);
  assert.equal((await calls.call('get_trades', { venue: 'hyperliquid' }, ok)).result.structuredContent.kind, 'x');
  const slow = await calls.call('run_code', {}, () => wait(80, ok({ kind: 'code_run' })));
  assert.equal(slow.result.structuredContent.kind, 'code_run', 'no deadline on a non-source tool');
});

test('hedge: a fast primary wins and the fallback never starts', async () => {
  let fallbackRan = false;
  const r = await hedge(() => wait(5, 'coinbase'), () => { fallbackRan = true; return 'binance'; }, { delayMs: 50 });
  assert.deepEqual(r, { value: 'coinbase', winner: 'primary', hedged: false });
  await wait(60);assert.equal(fallbackRan, false);
});

test('hedge: a slow primary is raced by the fallback after the delay, never after the primary gives up', async () => {
  const started = Date.now(), r = await hedge(() => wait(300, 'coinbase'), () => wait(10, 'binance'), { delayMs: 30 });
  assert.deepEqual(r, { value: 'binance', winner: 'fallback', hedged: true });
  assert.ok(Date.now() - started < 150, 'the fallback answers while the primary is still in flight');
});

test('hedge: a failed primary starts the fallback at once; both failing reports the primary error', async () => {
  const started = Date.now(), r = await hedge(() => Promise.reject(Error('HTTP 451')), () => wait(5, 'binance'), { delayMs: 500 });
  assert.equal(r.winner, 'fallback');assert.ok(Date.now() - started < 100);
  await assert.rejects(hedge(() => Promise.reject(Error('coinbase down')), () => Promise.reject(Error('binance down')), { delayMs: 5 }), /coinbase down/);
  await assert.rejects(hedge(() => Promise.reject(Error('only one')), null), /only one/);
});

test('hedgeRead: a slow primary is raced after its p95 delay; a primary with an open breaker goes straight to the fallback', async t => {
  const { calls } = fixture(t, { hedgeFloorMs: 30 });
  const raced = await calls.hedgeRead('series:coinbase', () => wait(300, 'coinbase'), () => wait(5, 'binance'));
  assert.deepEqual(raced, { value: 'binance', winner: 'fallback', hedged: true });
  await calls.hedgeRead('series:coinbase', () => Promise.reject(Error('fetch failed')), () => 'binance');
  let primaryRan = false;
  const skipped = await calls.hedgeRead('series:coinbase', () => { primaryRan = true; return 'coinbase'; }, () => 'binance');
  assert.equal(skipped.winner, 'fallback');assert.equal(primaryRan, false, 'a primary in its breaker window is not called');
});
