// The saved-run contract over time: versioned calculation and render so old
// receipts keep reproducing, Stop that cannot save a run afterwards, and
// freshness that says when a provider gave no time of its own.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { RENDER_VERSION, buildRender, createVenueCompare, renderers, runEvents } from '../research/venue-compare.mjs';
import { calculateVenueCompare, calculateVenueCompareV1, CALC_VERSION } from '../research/venue-compare-calc.mjs';
import { openRunStore } from '../research/research-run-store.mjs';
import { canonicalJson, sha256 } from '../research/evidence-snapshot.mjs';

const QUESTION = 'How does BTC compare between Backpack and Hyperliquid?';
const json = (value, status = 200) => new Response(JSON.stringify(value), { status, headers: { 'content-type': 'application/json' } });
const backpackBody = { asks: [['75699.3', '0.0099'], ['75699.2', '0.5']], bids: [['75698.5', '0.33009'], ['75698.6', '0.60327']], lastUpdateId: '7613364991', timestamp: 1794079646720838 };
const hyperliquidBody = [{ universe: [{ name: 'ETH' }, { name: 'BTC' }] }, [{ midPx: '1.0' }, { midPx: '75773.5', markPx: '75773.0', oraclePx: '75790.3', prevDayPx: '75699.0', funding: '0.0000125' }]];
const polymarketBody = { events: [{ title: 'Bitcoin above 80k', slug: 'btc-80k', markets: [{ question: 'Will BTC close above 80k?', closed: false, outcomes: '["Yes","No"]', outcomePrices: '["0.455","0.545"]', clobTokenIds: '["11","22"]', endDate: '2026-12-31' }] }] };

// `hold` (role -> promise) keeps that provider's reply until the promise settles or the request
// is aborted; `deaf` providers ignore aborts. `signals` collects each request's signal by role.
function providers({ hold = {}, deaf = [], onPolymarket, signals = {} } = {}) {
  return async (url, options = {}) => {
    const text = String(url);
    const role = text.includes('backpack') ? 'backpack' : text.includes('hyperliquid') ? 'hyperliquid' : text.includes('polymarket') ? 'polymarket' : null;
    if (!role) throw new Error(`Unexpected request: ${text}`);
    if (role === 'hyperliquid' && JSON.parse(options.body).dex === 'xyz') return json([{ universe: [] }, []]);
    (signals[role] ??= []).push(options.signal ?? null);
    if (hold[role]) {
      await new Promise((resolve, reject) => {
        hold[role].then(resolve);
        if (!deaf.includes(role)) options.signal?.addEventListener('abort', () => reject(options.signal.reason ?? new Error('aborted')), { once: true });
      });
    }
    if (role === 'polymarket') onPolymarket?.();
    return json({ backpack: backpackBody, hyperliquid: hyperliquidBody, polymarket: polymarketBody }[role]);
  };
}

function setup(t, options) {
  const home = mkdtempSync(join(tmpdir(), 'research-contract-'));
  let time = 1794079646000;
  const venues = createVenueCompare({ home, fetchImpl: providers(options), now: () => (time += 10) });
  t.after(() => { venues.close(); rmSync(home, { recursive: true, force: true }); });
  return { home, venues };
}

const receiptCount = home => {
  const db = new DatabaseSync(join(home, 'research-runs.sqlite'), { readOnly: true });
  try { return db.prepare('SELECT count(*) AS n FROM run_receipts').get().n; } finally { db.close(); }
};

// --- versions -------------------------------------------------------------------

test('a new receipt names the render version that drew it', async t => {
  const { venues } = setup(t);
  const payload = await venues.tool({ question: QUESTION }).handler({});
  const reopened = venues.reopen(payload.run_id);
  assert.equal(reopened.receipt.render_version, RENDER_VERSION);
  assert.equal(reopened.reproduced, true, reopened.mismatches.join());
});

test('a receipt saved before render versions still reproduces with the renderer that drew it', async t => {
  const { home, venues } = setup(t);
  const first = await venues.tool({ question: QUESTION }).handler({});
  const { snapshots } = venues.reopen(first.run_id);
  const store = openRunStore({ home });
  t.after(() => store.close());
  const legacy = store.createRun({ threadId: null, question: QUESTION, tool: 'compare_venue_prices', args: {}, limits: {} });
  for (const [role, snapshot] of Object.entries(snapshots)) store.addSnapshot(legacy, role, snapshot);
  const calculation = calculateVenueCompare(snapshots);
  store.commit(legacy, { calculation, render: renderers.get('1')({ snapshots, calculation }) }); // no render_version, as before
  const reopened = venues.reopen(legacy);
  assert.equal(reopened.receipt.render_version, undefined);
  assert.equal(reopened.reproduced, true, reopened.mismatches.join());
  assert.ok(reopened.events.some(e => e.type === 'ui_spec'), 'the table is drawn again');
});

test('a receipt naming a renderer this code no longer has is reported, not redrawn', async t => {
  const { home, venues } = setup(t);
  const payload = await venues.tool({ question: QUESTION }).handler({});
  const db = new DatabaseSync(join(home, 'research-runs.sqlite'));
  const row = db.prepare('SELECT id, body FROM run_receipts WHERE run_id=?').get(payload.run_id);
  const body = { ...JSON.parse(row.body), render_version: '99' };
  db.exec('DROP TRIGGER receipts_no_update');
  db.prepare('UPDATE run_receipts SET id=?, body=? WHERE run_id=?').run(sha256(canonicalJson(body)), canonicalJson(body), payload.run_id);
  db.close();
  const reopened = venues.reopen(payload.run_id);
  assert.equal(reopened.reproduced, false);
  assert.ok(reopened.mismatches.includes('render:unknown-version'), reopened.mismatches.join());
  assert.deepEqual(reopened.events.map(e => e.type), ['run_receipt']);
});

test('the calculation and render for a fixed run are pinned: changing either needs a new version', async t => {
  const { venues } = setup(t);
  const { snapshots: saved } = venues.reopen((await venues.tool({ question: QUESTION }).handler({})).run_id);
  // Cards come from the market-data modules and are copied as saved; pin only what this module computes.
  const snapshots = Object.fromEntries(Object.entries(saved).map(([role, snapshot]) => [role, { ...snapshot, card: null }]));
  // Old versions are frozen: their hashes for this run never change.
  const v1 = calculateVenueCompareV1(snapshots);
  assert.equal(sha256(canonicalJson(v1)), PINNED.calculation_v1, 'calculation v1 changed; it must stay as it was');
  assert.equal(sha256(canonicalJson(renderers.get('2')({ snapshots, calculation: v1 }))), PINNED.render_v2, 'render v2 changed; it must stay as it was');
  // Current versions: changing either needs a new version and the old one kept.
  const calculation = calculateVenueCompare(snapshots);
  assert.equal(CALC_VERSION, '2');
  assert.equal(sha256(canonicalJson(calculation)), PINNED.calculation_v2, 'calculation output changed: bump CALC_VERSION and keep the old function registered');
  assert.equal(sha256(canonicalJson(renderers.get('3')({ snapshots, calculation }))), PINNED.render_v3, 'render v3 changed; it must stay as it was');
  assert.equal(RENDER_VERSION, '4');
  assert.equal(sha256(canonicalJson(buildRender({ snapshots, calculation }))), PINNED.render_v4, 'render changed: bump RENDER_VERSION and keep the old renderer registered');
});

// --- stop -----------------------------------------------------------------------

test('Stop while a provider is still answering saves nothing', async t => {
  const { home, venues } = setup(t, { hold: { hyperliquid: new Promise(() => {}) } });
  const controller = new AbortController();
  const running = venues.tool({ question: QUESTION, signal: controller.signal }).handler({});
  setTimeout(() => controller.abort(new Error('Stopped by the user')), 30);
  await assert.rejects(running, /Stopped by the user/);
  assert.equal(receiptCount(home), 0);
  const db = new DatabaseSync(join(home, 'research-runs.sqlite'), { readOnly: true });
  const run = db.prepare('SELECT status, failure FROM research_runs').get();
  db.close();
  assert.equal(run.status, 'failed');
  assert.match(run.failure, /^Stopped before saving/);
});

test('Stop that lands after the reads but before the save still saves nothing', async t => {
  const controller = new AbortController();
  const { home, venues } = setup(t, { onPolymarket: () => controller.abort(new Error('Stopped by the user')) });
  await assert.rejects(venues.tool({ question: QUESTION, signal: controller.signal }).handler({}), /Stopped by the user/);
  assert.equal(receiptCount(home), 0);
});

test('Stop returns at once even when a provider ignores it', async t => {
  const { home, venues } = setup(t, { hold: { hyperliquid: new Promise(() => {}) }, deaf: ['hyperliquid'] });
  const controller = new AbortController();
  const started = Date.now();
  const running = venues.tool({ question: QUESTION, signal: controller.signal }).handler({});
  setTimeout(() => controller.abort(new Error('user pressed Stop')), 30);
  await assert.rejects(running, /user pressed Stop/);
  assert.ok(Date.now() - started < 2000, `took ${Date.now() - started} ms; the per-source timeout is 12 s`);
  assert.equal(receiptCount(home), 0);
});

test('Stop cancels the provider requests themselves', async t => {
  const signals = {};
  const { venues } = setup(t, { hold: { hyperliquid: new Promise(() => {}) }, signals });
  const controller = new AbortController();
  const running = venues.tool({ question: QUESTION, signal: controller.signal }).handler({});
  setTimeout(() => controller.abort(new Error('user pressed Stop')), 30);
  await assert.rejects(running);
  const held = signals.hyperliquid.filter(Boolean);
  assert.ok(held.length > 0 && held.every(signal => signal.aborted), 'the held Hyperliquid request saw the abort');
});

test('a saved visual the catalog no longer accepts is not drawn, but the receipt still shows', () => {
  const events = runEvents({ run_id: 'r', committed: true, receipt_id: 'x', comparable: true, reasons: [], citations: [], render: { visual: { kind: 'no_longer_supported' } } });
  assert.deepEqual(events.map(e => e.type), ['run_receipt']);
});

// --- freshness ------------------------------------------------------------------

test('each citation says whether its provider reported a time; unknown freshness is stated, not implied', async t => {
  const { venues } = setup(t);
  const payload = await venues.tool({ question: QUESTION }).handler({});
  const byRole = Object.fromEntries(payload.citations.map(c => [c.role, c]));
  assert.equal(byRole.backpack.freshness, 'provider_time_checked', 'only after the age was compared');
  assert.equal(byRole.backpack.provider_time.timestamp, 1794079646720838);
  assert.equal(byRole.backpack.provider_time.unit, 'microseconds');
  assert.equal(typeof byRole.backpack.provider_age_ms, 'number');
  assert.equal(byRole.hyperliquid.freshness, 'unknown');
  assert.equal(byRole.hyperliquid.provider_time, null);
  assert.equal(byRole.polymarket.freshness, 'unknown');
  assert.deepEqual(payload.freshness_unknown, ['hyperliquid', 'polymarket']);
  // The fixture's book time is 660 ms ahead of the receipt clock, inside the 2000 ms allowance: the
  // citation carries it (the receipt line shows it), and the card shows no negative age.
  assert.equal(byRole.backpack.provider_age_ms, -660);
  assert.ok(!payload.render.visual.metrics.some(m => m.label === 'Book age'), 'no negative age shown as a metric');
});

// --- render v4: the owner found v3's four-column table with full URLs unreadable (2026-11-08) ----

test('render v4 is a two-column table of exact figures with short units; sources and notes leave the rows', async t => {
  const { venues } = setup(t);
  const { visual } = (await venues.tool({ question: QUESTION }).handler({})).render;
  assert.deepEqual(visual.grid.columns.map(c => c.key), ['measure', 'value']);
  const rows = Object.fromEntries(visual.grid.records.map(r => [r.measure, r.value]));
  assert.deepEqual(Object.keys(rows), ['Backpack bid', 'Backpack ask', 'Backpack midpoint', 'Backpack spread', 'Hyperliquid midpoint', 'Backpack − Hyperliquid', 'Difference']);
  assert.equal(rows['Hyperliquid midpoint'], '75773.5 USD', 'trailing zeros trimmed, value still exact');
  assert.match(rows.Difference, /^-?\d+(\.\d+)? bps$/);
  assert.ok(visual.grid.records.every(r => !/https?:/.test(r.value)), 'no URLs in the table');
  assert.match(visual.summary, /^Backpack is [\d.]+ bps (below|above) Hyperliquid's midpoint\./);
  assert.deepEqual(visual.metrics.map(m => m.label).slice(0, 2), ['Difference', 'Backpack spread']);
});

test('render v4 shows a positive book age as a metric and on the source line', () => {
  const snapshots = { backpack: { observed_at_ms: 1, source_url: 'https://api.backpack.exchange/api/v1/depth?symbol=BTC_USDC_PERP&limit=5', provider_time: { timestamp: 1, unit: 'microseconds' } },
    hyperliquid: { observed_at_ms: 1, source_url: 'https://api.hyperliquid.xyz/info', provider_time: null } };
  const calculation = { calc_id: 'venue-compare', calc_version: '2', backpack: { best_bid: '1.10', best_ask: '1.30', mid: '1.20', spread_bps: '1666.6667', book_age_ms: 73 },
    hyperliquid: { mid: '1.00000000' }, basis: { backpack_minus_hyperliquid: '0.20', bps_of_hyperliquid: '2000.0000' }, reasons: [], flags: [] };
  const { visual } = buildRender({ snapshots, calculation });
  assert.deepEqual(visual.metrics.find(m => m.label === 'Book age'), { label: 'Book age', value: '73 ms', detail: 'Backpack, at receipt' });
  assert.equal(visual.summary, "Backpack is 2000 bps above Hyperliquid's midpoint.");
  assert.equal(visual.grid.records.find(r => r.measure === 'Hyperliquid midpoint').value, '1 USD');
});

test('render v4 states a missing comparison and every check in its finding line', () => {
  const snapshots = { backpack: { observed_at_ms: 1, source_url: 'https://api.backpack.exchange/api/v1/depth?symbol=BTC_USDC_PERP&limit=5', provider_time: null },
    hyperliquid: { observed_at_ms: 1, source_url: 'https://api.hyperliquid.xyz/info', provider_time: null } };
  const calculation = { calc_id: 'venue-compare', calc_version: '2', backpack: { best_bid: null, best_ask: null, mid: null, spread_bps: null, book_age_ms: null },
    hyperliquid: { mid: null }, basis: { backpack_minus_hyperliquid: null, bps_of_hyperliquid: null }, reasons: ['Hyperliquid reported no BTC mid'], flags: ['Backpack gave no usable book time; the book\'s age is unknown'] };
  const { visual } = buildRender({ snapshots, calculation });
  assert.equal(visual.summary, 'No comparison: Hyperliquid reported no BTC mid. Check: Backpack gave no usable book time; the book\'s age is unknown.');
  assert.ok(visual.grid.records.every(r => r.value === 'Unavailable'));
  assert.equal(visual.assumptions, 'Snapshots, not fills. USDC counted as 1 USD.', 'freshness lives on the receipt line, not the card');
  assert.deepEqual(visual.metrics, []);
});

const PINNED = {
  calculation_v1: '1db4c1ff1a3afc25298a51256e9144e46b3f566a14e85b4498f6b45b3254349f',
  render_v2: 'b632eb5ce0941d879cc9b9e0015d495be6fd727d8bb277620c72fc16287e4da7',
  calculation_v2: '040fce10d721136e5536d91ccbecfb155e1ad342a2b36782039f2e5b8bcae09c',
  render_v3: '92fbad04081fb769d33427bcbabcc6db44293ddf1f2128495aef37139a1b37cb',
  render_v4: '18f2abf6c6846d56a51aa256085aff96c67f41a184d2e5c9b0c2af7c1dcc7aa0',
};

// --- calculation v2: findings of the 2026-11-07 independent review -----------------------

const snap = ({ bids = [['75698.6', '1']], asks = [['75699.2', '1']], ts = 1794079646000000, bpAt = 1794079646000, hlAt = 1794079646000, midPx = '75773.5', markPx = '75773.0', outcomes = [{ label: 'Yes', price: '0.455' }] } = {}) => ({
  backpack: { observed_at_ms: bpAt, provider_time: { timestamp: ts, unit: 'microseconds' }, fields: { bids, asks } },
  hyperliquid: { observed_at_ms: hlAt, fields: { midPx, markPx } },
  polymarket: { fields: { markets: [{ question: 'Will BTC close above 80k?', outcomes }] } },
});

test('v2: a book older than the limit is refused; a fresh one is not', () => {
  for (const ageS of [90, 3 * 86400]) {
    const r = calculateVenueCompare(snap({ ts: (1794079646000 - ageS * 1000) * 1000 }));
    assert.equal(r.basis.comparable, false, `${ageS} s old`);
    assert.match(r.reasons.join(), /Backpack book is \d+ s old, over the 10 s limit/);
  }
  assert.equal(calculateVenueCompare(snap()).basis.comparable, true);
  const zero = calculateVenueCompare(snap({ ts: 0 }));
  assert.equal(zero.backpack.book_age_ms, null);
  assert.match(zero.flags.join(), /age is unknown/, 'a zero timestamp is unknown, not fresh');
});

test('v2: a book level that does not parse refuses the book instead of picking a worse level', () => {
  const r = calculateVenueCompare(snap({ bids: [['7.56986e4', '1'], ['75000.0', '1']] }));
  assert.equal(r.backpack.best_bid, null);
  assert.equal(r.basis.comparable, false);
  assert.match(r.reasons.join(), /1 level\(s\) that do not parse/);
});

test('v2: large venue gaps, wide spreads and mid far from mark are flagged, numbers kept', () => {
  const gap = calculateVenueCompare(snap({ bids: [['79567.0', '1']], asks: [['79567.4', '1']] }));
  assert.equal(gap.basis.comparable, true, 'the number stays visible');
  assert.match(gap.flags.join(), /Venues differ by 500\.\d+ bps, over the 100 bps check/);
  const wide = calculateVenueCompare(snap({ bids: [['75000', '1']], asks: [['76500', '1']] }));
  assert.match(wide.flags.join(), /Backpack spread is \d+\.\d+ bps, over the 50 bps check/);
  const mark = calculateVenueCompare(snap({ markPx: '68196.0' }));
  assert.match(mark.flags.join(), /Hyperliquid mid is \d+\.\d+ bps from its mark price/);
  assert.deepEqual(calculateVenueCompare(snap()).flags, []);
});

test('v2: tiny prices give a reason instead of a division error', () => {
  const r = calculateVenueCompare(snap({ midPx: '0.000000001' }));
  assert.match(r.reasons.join(), /Hyperliquid mid rounds to zero/);
  const book = calculateVenueCompare(snap({ bids: [['0.000000001', '1']], asks: [['0.000000002', '1']] }));
  assert.match(book.reasons.join(), /Backpack midpoint rounds to zero/);
});

test('v2: a Polymarket market with an invalid or missing outcome price is dropped with a reason', () => {
  for (const outcomes of [[{ label: 'Yes', price: '0.6' }, { label: 'No', price: '1.4' }], [{ label: 'Yes', price: null }], []]) {
    const r = calculateVenueCompare(snap({ outcomes }));
    assert.deepEqual(r.polymarket.markets, []);
    assert.match(r.reasons.join(), /Polymarket market dropped/);
  }
});

test('v2: a receipt from calculation v1 still reproduces', async t => {
  const { home, venues } = setup(t);
  const first = await venues.tool({ question: QUESTION }).handler({});
  const { snapshots } = venues.reopen(first.run_id);
  const store = openRunStore({ home });
  t.after(() => store.close());
  const old = store.createRun({ threadId: null, question: QUESTION, tool: 'compare_venue_prices', args: {}, limits: {} });
  for (const [role, snapshot] of Object.entries(snapshots)) store.addSnapshot(old, role, snapshot);
  const calculation = calculateVenueCompareV1(snapshots);
  store.commit(old, { calculation, render: renderers.get('2')({ snapshots, calculation }), renderVersion: '2' });
  const reopened = venues.reopen(old);
  assert.equal(reopened.calculation.calc_version, '1');
  assert.equal(reopened.reproduced, true, reopened.mismatches.join());
});
