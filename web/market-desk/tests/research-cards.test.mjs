// Research cards are stored, versioned specs drawn from a closed list of sources. These tests drive the public module
// with a fake tool runner (the only external seam) and a temporary store.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { createResearchCards } from '../research/research-cards.mjs';

const NOW = 1_794_000_000;
const priceRows = days => Array.from({ length: days }, (_, i) => ({ time: new Date((NOW - (days - i) * 86400) * 1000).toISOString(), values: { PriceUSD: 70_000 + i } }));

function setup({ fail = () => false, observedAt = () => NOW - 60 } = {}) {
  const home = mkdtempSync(join(tmpdir(), 'research-cards-'));
  const calls = [];
  let clock = NOW * 1000;
  const runTool = async (name, args) => {
    calls.push({ name, args });
    if (fail(name, args)) return { error: 'provider unreachable' };
    if (name === 'get_free_crypto_metrics') return { kind: 'coinmetrics', source: 'Coin Metrics Community API', observed_at: observedAt(), rows: args.asset === 'nodata' ? [] : priceRows(400), note: 'Fixture.' };
    if (name === 'get_macro_board') return { source: 'Hyperliquid', observed_at: observedAt(), quotes: [{ label: 'Gold', status: 'available', price: 4000, change_pct: -0.25 }, { label: 'JPY', status: 'available', price: 158.4, change_pct: 0.15 }] };
    if (name === 'get_backpack_depth') return { kind: 'backpack_book', source: 'Backpack public depth', observed_at: observedAt(), best_bid: 99, best_ask: 101, bids: [[99, 1]], asks: [[101, 2]] };
    throw new Error(`unexpected tool ${name}`);
  };
  const cards = createResearchCards({ home, runTool, now: () => clock });
  return { cards, calls, home, advance: s => { clock += s * 1000; }, done: () => { cards.close(); rmSync(home, { recursive: true, force: true }); } };
}

test('a card is saved only after its source answers with rows; a failed or empty read saves nothing', async () => {
  const t = setup({ fail: name => name === 'get_macro_board' });
  try {
    await assert.rejects(t.cards.create({ title: 'Macro', source: 'macro_board' }, { threadId: 't1' }), /provider unreachable/);
    const [create] = t.cards.tools({ threadId: 't1' });
    const empty = await create.handler({ title: 'Nothing', source: 'crypto_price', params: { asset: 'nodata' } });
    assert.match(empty.error, /no usable rows.*nothing saved/);
    const bad = await create.handler({ title: 'BTC', source: 'crypto_price', params: { asset: 'btc' }, view: 'sankey' });
    assert.match(bad.error, /view for crypto_price must be one of time_series, area, table/);
    const unknown = await create.handler({ title: 'FX', source: 'usd_jpy_history' });
    assert.match(unknown.error, /source must be one of/);
    assert.deepEqual(t.cards.list().cards, [], 'no card was stored');
  } finally { t.done(); }
});

test('a saved card renders from a fresh read through the schema-checked visual, with its age and status', async () => {
  const t = setup();
  try {
    const made = await t.cards.create({ title: 'BTC price', source: 'crypto_price', params: { asset: 'btc', range: '1y' }, view: 'area' }, { threadId: 't1' });
    assert.equal(made.kind, 'research_card');
    assert.equal(made.card.status, 'live');
    assert.equal(made.card.version, 1);
    assert.equal(made.visual.kind, 'area');
    assert.equal(made.visual.title, 'BTC price');
    assert.equal(made.visual.rows.length, 400);
    assert.equal(made.card.age_seconds, 86400, 'a daily history is as old as its newest value, not its fetch time');
    const read = t.calls.find(c => c.name === 'get_free_crypto_metrics');
    assert.deepEqual(read.args.metrics, ['PriceUSD']);
    assert.equal(read.args.start_time, new Date((NOW - 366 * 86400) * 1000).toISOString().slice(0, 10), 'range 1y reads from one year back');
  } finally { t.done(); }
});

test('edits are versions; undo restores the version before, walks back, and stops at the first', async () => {
  const t = setup();
  try {
    const { card } = await t.cards.create({ title: 'BTC', source: 'crypto_price', params: { asset: 'btc', range: '1y' } }, { threadId: 't1' });
    const v2 = await t.cards.update({ card_id: card.id, params: { range: '5y' } });
    assert.equal(v2.card.version, 2);
    assert.equal(v2.card.params.range, '5y');
    const v3 = await t.cards.update({ card_id: card.id, view: 'table' });
    assert.equal(v3.visual.kind, 'data_grid');
    const undo1 = await t.cards.update({ card_id: card.id, undo: true });
    assert.equal(undo1.card.version, 4);
    assert.equal(undo1.card.view, 'time_series');
    assert.equal(undo1.card.params.range, '5y', 'first undo returns to version 2');
    const undo2 = await t.cards.update({ card_id: card.id, undo: true });
    assert.equal(undo2.card.params.range, '1y', 'second undo returns to version 1');
    await assert.rejects(t.cards.update({ card_id: card.id, undo: true }), /Nothing to undo/);
    assert.deepEqual(t.cards.history(card.id).versions.map(v => v.reason), ['created', 'changed params', 'changed view', 'undo to version 2', 'undo to version 1']);
    await assert.rejects(t.cards.update({ card_id: card.id, source: 'macro_board' }), /keeps its source/);
  } finally { t.done(); }
});

test('moving to a dashboard and removing are versions too; a removed card reads nothing and undo brings it back', async () => {
  const t = setup();
  try {
    const gold = (await t.cards.create({ title: 'Macro list', source: 'macro_board' }, { threadId: 't1' })).card;
    const btc = (await t.cards.create({ title: 'BTC', source: 'crypto_price', params: { asset: 'btc' } }, { threadId: 't2' })).card;
    await t.cards.update({ card_id: btc.id, dashboard: 'Macro', position: 1 });
    await t.cards.update({ card_id: gold.id, dashboard: 'Macro', position: 0 });
    assert.deepEqual(t.cards.list({ dashboard: 'Macro' }).cards.map(c => c.title), ['Macro list', 'BTC'], 'dashboard order follows position');
    assert.deepEqual(t.cards.list().dashboards, [{ name: 'Macro', cards: 2 }]);
    const before = t.calls.length;
    const removed = await t.cards.update({ card_id: btc.id, remove: true });
    assert.equal(removed.card.status, 'removed');
    assert.equal(removed.visual, null);
    assert.equal(t.calls.length, before, 'removing does not read the source');
    assert.deepEqual(t.cards.list({ dashboard: 'Macro' }).cards.map(c => c.title), ['Macro list']);
    await assert.rejects(t.cards.update({ card_id: btc.id, title: 'BTC again' }), /removed; undo/);
    const back = await t.cards.update({ card_id: btc.id, undo: true });
    assert.equal(back.card.status, 'live');
    assert.equal(back.card.dashboard, 'Macro');
  } finally { t.done(); }
});

test('a card whose source dies shows no figures, only the error and the age of its last good read', async () => {
  let down = false;
  const t = setup({ fail: () => down });
  try {
    const { card } = await t.cards.create({ title: 'Macro', source: 'macro_board', view: 'bar' }, { threadId: 't1' });
    t.advance(3 * 3600);
    down = true;
    const dead = await t.cards.render(card.id);
    assert.equal(dead.card.status, 'dead');
    assert.equal(dead.visual, null);
    assert.equal(dead.book, null);
    assert.match(dead.card.error, /provider unreachable/);
    assert.equal(dead.card.last_good_age_seconds, 3 * 3600 + 60);
    assert.ok(!JSON.stringify(dead).includes('4000'), 'no stale price leaks into a dead card');
  } finally { t.done(); }
});

test('a read older than the source allows is marked stale, not live', async () => {
  const t = setup({ observedAt: () => NOW - 3600 });
  try {
    const made = await t.cards.create({ title: 'Book', source: 'backpack_book', params: { symbol: 'BTC_USDC' } }, { threadId: 't1' });
    assert.equal(made.card.status, 'stale');
    assert.deepEqual(made.book.bids, [[99, 1]]);
    assert.equal(made.visual, null);
  } finally { t.done(); }
});

test('a frozen card renders its snapshot without reading the source again', async () => {
  const t = setup();
  try {
    const { card } = await t.cards.create({ title: 'Frozen macro', source: 'macro_board', refresh: { policy: 'frozen' } }, { threadId: 't1' });
    const reads = t.calls.length;
    t.advance(86400);
    const again = await t.cards.render(card.id);
    assert.equal(t.calls.length, reads, 'no read on render');
    assert.equal(again.card.status, 'frozen');
    assert.equal(again.visual.grid.records[0].price, 4000);
    await assert.rejects(t.cards.update({ card_id: card.id, refresh: { policy: 'interval', minutes: 1 } }), /interval refresh needs whole minutes from 5/);
  } finally { t.done(); }
});

test('stored versions cannot be rewritten or deleted', async () => {
  const t = setup();
  try {
    const { card } = await t.cards.create({ title: 'Macro', source: 'macro_board' }, { threadId: 't1' });
    const db = new DatabaseSync(join(t.home, 'research-cards.sqlite'));
    try {
      assert.throws(() => db.prepare("UPDATE card_versions SET spec='{}' WHERE card_id=?").run(card.id), /immutable/);
      assert.throws(() => db.prepare('DELETE FROM card_versions WHERE card_id=?').run(card.id), /retained/);
      assert.throws(() => db.prepare('DELETE FROM cards WHERE id=?').run(card.id), /retained/);
    } finally { db.close(); }
  } finally { t.done(); }
});

test('a series longer than a chart holds keeps its whole range: evenly sampled, first and newest kept, and it says so', async () => {
  const { thinRows } = await import('../research/research-cards.mjs');
  const rows = Array.from({ length: 1827 }, (_, i) => ({ at: i, value: i }));
  const { rows: kept, step } = thinRows(rows);
  assert.ok(kept.length <= 1000, `${kept.length} points`);
  assert.equal(kept[0].at, 0, 'the start of the range is kept');
  assert.equal(kept.at(-1).at, 1826, 'the newest value is kept');
  assert.equal(step, 2);
  const t = setup();
  try {
    const made = await t.cards.create({ title: 'BTC 5y', source: 'crypto_price', params: { asset: 'btc', range: '5y' } }, { threadId: 't1' });
    assert.equal(made.visual.rows.length, 400, 'a short series is drawn whole');
    assert.equal(made.visual.summary, undefined);
  } finally { t.done(); }
});

test('a USD/JPY card reads Hyperliquid candles for xyz:JPY and draws them as candles or a line, labelled as perpetual prices', async () => {
  const home = mkdtempSync(join(tmpdir(), 'research-cards-hl-'));
  const day = 86400;
  const rows = Array.from({ length: 30 }, (_, i) => ({ time: NOW - (30 - i) * day, close_time: NOW - (29 - i) * day - 1, open: 150 + i * .1, high: 151 + i * .1, low: 149 + i * .1, close: 150.5 + i * .1, volume: 10 }));
  const calls = [];
  const cards = createResearchCards({ home, now: () => NOW * 1000, runTool: async (name, args) => { calls.push({ name, args }); return { kind: 'hyperliquid_candles', source: 'Hyperliquid public candles', coin: args.coin, interval: args.interval, observed_at: NOW, rows, note: 'Hyperliquid perpetual trade-price candles from a builder-deployed market, not cash-market quotes.' }; } });
  try {
    const made = await cards.create({ title: 'USD/JPY', source: 'hyperliquid_candles', params: { coin: 'USD/JPY', range: '3m' } }, { threadId: 't1' });
    assert.deepEqual(calls[0], { name: 'get_hyperliquid_candles', args: { coin: 'xyz:JPY', interval: '1d', days: 92 } });
    assert.equal(made.card.params.coin, 'xyz:JPY');
    assert.equal(made.visual.kind, 'candlestick');
    assert.equal(made.visual.rows.length, 30);
    assert.equal(made.visual.rows[0].label, new Date((NOW - 30 * day) * 1000).toISOString().slice(0, 10));
    assert.match(made.visual.assumptions, /not cash-market quotes/);
    assert.equal(made.card.age_seconds, day, 'aged by the newest candle');
    const line = await cards.update({ card_id: made.card.id, view: 'time_series' });
    assert.equal(line.visual.rows.at(-1).value, 150.5 + 29 * .1);
    await assert.rejects(cards.create({ title: 'Bad', source: 'hyperliquid_candles', params: { coin: 'not a coin!' } }), /Hyperliquid perpetual/);
  } finally { cards.close(); rmSync(home, { recursive: true, force: true }); }
});

test('a Polymarket–Kalshi card shows both venues as a table or both daily prices on one chart', async () => {
  const home = mkdtempSync(join(tmpdir(), 'research-cards-pair-'));
  const payload = { kind: 'venue_pair', source: 'Polymarket CLOB and Kalshi public data', observed_at: NOW - 60, gap_pp: 0.5,
    venues: [{ venue: 'Polymarket', outcome: 'Yes', bid: 0.75, ask: 0.77, midpoint: 0.76, rules: 'Upper bound rises 25 bps.' }, { venue: 'Kalshi', outcome: 'Hike 25bps', bid: 0.76, ask: 0.77, midpoint: 0.765, rules: 'Fed does a Hike of 25bps.' }],
    history: [{ at: NOW - 2 * 86400, label: '2026-11-06', polymarket: 0.66, kalshi: 0.65 }, { at: NOW - 86400, label: '2026-11-07', polymarket: 0.765, kalshi: 0.77 }], note: 'An explicit pair.' };
  const calls = [];
  const cards = createResearchCards({ home, now: () => NOW * 1000, runTool: async (name, args) => { calls.push({ name, args }); return payload; } });
  try {
    const chart = await cards.create({ title: 'Fed hike, two venues', source: 'venue_pair', params: { polymarket_token_id: '123', kalshi_ticker: 'kxfeddecision-26dec-h25' } }, { threadId: 't1' });
    assert.deepEqual(calls[0], { name: 'compare_prediction_venues', args: { polymarket_token_id: '123', kalshi_ticker: 'KXFEDDECISION-26DEC-H25', days: 31 } });
    assert.deepEqual(chart.visual.series_names, ['Polymarket', 'Kalshi']);
    assert.deepEqual(chart.visual.rows.map(r => [r.value, r.after]), [[0.66, 0.65], [0.765, 0.77]]);
    assert.match(chart.visual.summary, /Kalshi minus Polymarket midpoint: \+0\.5 pp/);
    const table = await cards.update({ card_id: chart.card.id, view: 'data_grid' });
    assert.deepEqual(table.visual.grid.records.map(r => [r.venue, r.mid, r.rules]), [['Polymarket', '76¢', 'Upper bound rises 25 bps.'], ['Kalshi', '76.5¢', 'Fed does a Hike of 25bps.']]);
  } finally { cards.close(); rmSync(home, { recursive: true, force: true }); }
});
