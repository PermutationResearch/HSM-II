// THELMA positioning (2026-11-21): the pipeline's lane files carry the 13F holdings of the funds it tracks, FINRA
// off-exchange flow and SEC Form 4 insider trades. Funds and flow are Pro views on the site, so they are read only from
// a lane folder the host passes; insiders fall back to the public view. Only filed facts reach the model.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, writeFileSync, rmSync, utimesSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createThelma, createTools } from '../sources/thelma/thelma.mjs';

const NOW = Date.parse('2026-11-21T18:00:00Z');
const position = (rank, symbol, weight, value) => ({ rank, symbol, issuer: `${symbol} INC`, fund_weight: weight, reported_amount: value, bucket: 'ai_platforms', current_value_estimate: 1, entry_return_estimate_pct: -61 });
const manager = (key, name, reportDate, positions) => ({ manager_key: key, manager_name: name, manager_group: 'Tier 1 Watch', form: '13F-HR', latest_report_date: reportDate, latest_filing_date: '2026-11-13', filing_url: 'https://www.sec.gov/Archives/edgar/data/1/x-index.htm', position_count: positions.length, positions });
const radarRow = (symbol, holders) => ({ symbol, bucket: 'ai_platforms', common_manager_count: holders, common_value: 9e9, put_manager_count: 1, put_managers: ['Citadel Advisors LLC'], put_value: 1e9, call_manager_count: 2, call_managers: ['Jane Street Group, LLC', 'Citadel Advisors LLC'], call_value: 2e9, consensus_score: 50 });
const FUNDS = { manager_radar: {
  focus_managers: [
    manager('duquesne', 'Duquesne Family Office / Stanley Druckenmiller', '2026-09-30', [position(1, 'NVDA', 0.12, 6e8), position(2, 'GOOG', 0.08, 4e8)]),
    manager('altimeter', 'Altimeter Capital Management, LP', '2026-06-30', [position(1, 'NVDA', 0.30, 2e9)]),
    manager('d1-capital', 'D1 Capital Partners L.P.', '2026-06-30', [position(1, 'GOOG', 0.05, 1e8)]),
  ],
  by_symbol: { NVDA: radarRow('NVDA', 2), GOOG: radarRow('GOOG', 2) },
  top_consensus: [radarRow('GOOG', 2), radarRow('NVDA', 2)], option_watch: [radarRow('NVDA', 2)],
} };
const FLOW = { institutional_flow: { period_start: '2026-11-09', period_end: '2026-11-20', period_days: 10, default_signal_mode: 'squeeze_metrics', signal_modes: { squeeze_metrics: { label: 'SqueezeMetrics DPI', buy_rule: 'DPI ≥ 45%', sell_rule: 'DPI < 35%' } },
  market_summary: { dpi_share_pct: 48.81, dix_dollar_pct: 45.75, signal: 'Bearish', total_volume: 4.5e10, net_buying_proxy: -1.08e9 },
  market_wide: { pool_size: 100, most_bought: [{ symbol: 'AMD', dpi_pct: 62.39, buy_ratio: 1.66, signal: 'Buy' }], most_sold: [{ symbol: 'NVDA', dpi_pct: 31.87, buy_ratio: 0.47, signal: 'Sell' }] },
  thematic: { bitcoin_related: { label: 'Bitcoin-related', most_bought: [{ symbol: 'MSTR', dpi_pct: 36.8, buy_ratio: 0.58, signal: 'Neutral', last_price: 1 }], most_sold: [] } },
  watchlist: { most_bought: [{ symbol: 'SMALLCAP', dpi_pct: 62.39, buy_ratio: 1.66, signal: 'Buy', net_buy_volume: 4.9e7, dollar_effective_volume: 8.4e10, five_day_pct: -20.5, last_price: 424.39 }], most_sold: [] },
  by_symbol: { AMD: { symbol: 'AMD', dpi_pct: 62.39, buy_ratio: 1.66, signal: 'Buy', net_buy_volume: 4.9e7, dollar_effective_volume: 8.4e10, five_day_pct: -20.5, last_price: 424.39, bought_volume: 1.2e8, sold_volume: 7.4e7, interpretation: 'DPI strong.' } } } };
const txn = (date, symbol, direction, value) => ({ transaction_date: date, symbol, direction, transaction_label: direction === 'buy' ? 'Open-market purchase' : 'Open-market sale', open_market: true, shares: 1000, price_per_share: value / 1000, dollar_value: value, shares_owned_after: 5000, reporting_owner: 'DOE JANE', owner_roles: ['Director'], filing_url: 'https://www.sec.gov/Archives/edgar/data/2/y-index.html' });
const INSIDERS = { insider_trading: { as_of: '2026-11-20', lookback_days: 120, checked_symbol_count: 45, open_market_transaction_count: 3, summary: 'Checked 45/45 SEC issuers.' },
  transactions: [txn('2026-09-23', 'AVGO', 'sell', 8e7), txn('2026-11-20', 'SEI', 'buy', 2e5), txn('2026-10-02', 'AVGO', 'sell', 1e6)] };

function lanes(t, files = { '13f': FUNDS, flow: FLOW, insiders: INSIDERS }, asOf = '2026-11-20') {
  const dir = mkdtempSync(join(tmpdir(), 'thelma-lanes-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  for (const [name, payload] of Object.entries(files)) { mkdirSync(join(dir, name)); writeFileSync(join(dir, name, 'latest.json'), JSON.stringify({ as_of: asOf, payload })); }
  return dir;
}
const noSite = async () => { throw new Error('the site must not be read'); };

test('funds and flow are Pro data: without a lane folder they refuse instead of reading the site', async () => {
  const thelma = createThelma({ now: () => NOW, fetchImpl: noSite });
  await assert.rejects(thelma.funds({}), /Pro data read from the owner's local pipeline/);
  await assert.rejects(thelma.flow({}), /Pro data read from the owner's local pipeline/);
});

test('a stock lists the funds that hold it, largest first, with filed weights and option counts', async t => {
  const r = await createThelma({ now: () => NOW, artifactsDir: lanes(t) }).funds({ symbol: 'nvda' });
  assert.equal(r.mode, 'stock');
  assert.deepEqual(r.rows.map(x => [x.fund, x.weight_pct, x.value_usd, x.report_date]), [
    ['Altimeter Capital Management, LP', 30, 2e9, '2026-06-30'], ['Duquesne Family Office / Stanley Druckenmiller', 12, 6e8, '2026-09-30']], 'sorted by reported value, weights as percents');
  assert.deepEqual([r.funds_with_puts, r.funds_with_calls, r.put_holders], [1, 2, ['Citadel Advisors LLC']]);
  assert.deepEqual(r.latest_filings, [{ report_date: '2026-06-30', funds: 2 }, { report_date: '2026-09-30', funds: 1 }], 'funds counted per quarter, so mixed quarters show');
});

test('a class-share ticker finds its sibling, and an unheld stock is an answer, not an error', async t => {
  const thelma = createThelma({ now: () => NOW, artifactsDir: lanes(t) });
  assert.equal((await thelma.funds({ symbol: 'GOOGL' })).symbol, 'GOOG');
  const none = await thelma.funds({ symbol: 'ZZZZ' });
  assert.equal(none.covered, false);
  assert.match(none.note, /None of the 3 tracked funds reports ZZZZ/);
});

test('a fund name returns that fund\'s filed positions; an ambiguous name returns the candidates', async t => {
  const thelma = createThelma({ now: () => NOW, artifactsDir: lanes(t) });
  const one = await thelma.funds({ fund: 'Druckenmiller' });
  assert.equal(one.fund, 'Duquesne Family Office / Stanley Druckenmiller');
  assert.deepEqual(one.rows.map(x => x.symbol), ['NVDA', 'GOOG']);
  const many = await thelma.funds({ fund: 'capital' });
  assert.equal(many.mode, 'fund_matches');
  assert.deepEqual(many.matches, ['Altimeter Capital Management, LP', 'D1 Capital Partners L.P.']);
});

test('positions carry filed facts only, never the pipeline\'s price-since-filing estimates', async t => {
  const r = await createThelma({ now: () => NOW, artifactsDir: lanes(t) }).funds({ fund: 'altimeter' });
  assert.deepEqual(Object.keys(r.rows[0]).sort(), ['bucket', 'issuer', 'symbol', 'value_usd', 'weight_pct'], 'row order is the rank');
});

test('a filing that reports values in thousands is shown in dollars and says so', async t => {
  const scaled = (rank, symbol, value) => ({ ...position(rank, symbol, 0.2, value), latest_report_price: 0.27, current_price: 273.4 });
  const fundsFile = { manager_radar: { ...FUNDS.manager_radar, focus_managers: [...FUNDS.manager_radar.focus_managers, manager('baupost', 'Baupost / Seth Klarman', '2026-09-30', [scaled(1, 'AMZN', 932781), scaled(2, 'ELV', 495805), scaled(3, 'NTRA', 1000)])] } };
  const thelma = createThelma({ now: () => NOW, artifactsDir: lanes(t, { '13f': fundsFile }) });
  const r = await thelma.funds({ fund: 'klarman' });
  assert.deepEqual(r.rows.map(x => x.value_usd), [932781000, 495805000, 1000000]);
  assert.match(r.values_note, /thousands of dollars/);
  assert.equal((await thelma.funds({ fund: 'altimeter' })).values_note, undefined, 'a fund filing in dollars is left as filed');
});

test('a fund filing in dollars stays in dollars when one price is stale or a stock has run up', async t => {
  // The median decides: one broken price field (here a value per share near zero) or a big winner since filing
  // must not multiply a whole fund's values by 1000.
  const priced = (rank, symbol, value, reportPrice, currentPrice) => ({ ...position(rank, symbol, 0.2, value), latest_report_price: reportPrice, current_price: currentPrice });
  const fundsFile = { manager_radar: { ...FUNDS.manager_radar, focus_managers: [...FUNDS.manager_radar.focus_managers, manager('tiger', 'Tiger Global Management', '2026-09-30', [
    priced(1, 'META', 5e9, 600, 640), priced(2, 'MSFT', 3e9, 0.0004, 410), priced(3, 'SMCI', 2e9, 30, 290), priced(4, 'AMZN', 1e9, 190, 230)])] } };
  const r = await createThelma({ now: () => NOW, artifactsDir: lanes(t, { '13f': fundsFile }) }).funds({ fund: 'tiger' });
  assert.deepEqual(r.rows.map(x => x.value_usd), [5e9, 3e9, 2e9, 1e9], 'values were rescaled from one bad price');
  assert.equal(r.values_note, undefined);
});

test('flow gives one stock\'s lean, or the market with the most bought, and states its rule', async t => {
  const thelma = createThelma({ now: () => NOW, artifactsDir: lanes(t) });
  const amd = await thelma.flow({ symbol: 'AMD' });
  assert.deepEqual([amd.covered, amd.dpi_pct, amd.signal, amd.dollar_volume], [true, 62.39, 'Buy', 8.4e10]);
  const market = await thelma.flow({});
  assert.deepEqual([market.market.dpi_pct, market.most_bought[0].symbol, market.most_sold[0].symbol, market.pool, market.rule.buy], [48.81, 'AMD', 'NVDA', 'the 100 most traded names', 'DPI ≥ 45%'], 'ranked among the most traded names, not the whole watchlist');
  assert.deepEqual(market.themes, [{ label: 'Bitcoin-related', most_bought: [{ symbol: 'MSTR', dpi_pct: 36.8, signal: 'Neutral' }], most_sold: [] }]);
});

test('insiders read the lane file newest first, filter by stock, and fall back to the public view', async t => {
  const local = await createThelma({ now: () => NOW, fetchImpl: noSite, artifactsDir: lanes(t) }).insiders({ symbol: 'AVGO' });
  assert.deepEqual(local.rows.map(r => r.date), ['2026-10-02', '2026-09-23']);
  assert.deepEqual([local.buys, local.sells, local.source], [0, 2, 'THELMA pipeline lane files (SEC Form 4)']);
  const site = async () => new Response(JSON.stringify({ as_of: '2026-11-12', ...INSIDERS }), { status: 200 });
  const pub = await createThelma({ now: () => NOW, fetchImpl: site }).insiders({});
  assert.equal(pub.source, 'THELMA public insiders view (SEC Form 4)');
  assert.equal(pub.rows[0].symbol, 'SEI');
});

test('a rewritten lane file is read again; an unchanged one is not', async t => {
  const dir = lanes(t), thelma = createThelma({ now: () => NOW, artifactsDir: dir });
  assert.equal((await thelma.flow({})).as_of, '2026-11-20');
  const file = join(dir, 'flow', 'latest.json');
  writeFileSync(file, JSON.stringify({ as_of: '2026-11-21', payload: FLOW }));
  utimesSync(file, new Date(NOW), new Date(NOW + 60_000));
  assert.equal((await thelma.flow({})).as_of, '2026-11-21');
});

test('each default view stays within the 48 numbers an answer may cite', async t => {
  const many = n => Array.from({ length: n }, (_, i) => i);
  const big = { manager_radar: { ...FUNDS.manager_radar, focus_managers: [manager('wide', 'Wide Fund', '2026-09-30', many(40).map(i => position(i + 1, `S${i}`, 0.01, 1e6)))], by_symbol: Object.fromEntries(many(30).map(i => [`S${i}`, radarRow(`S${i}`, 1)])), top_consensus: many(30).map(i => radarRow(`S${i}`, 1)) } };
  const flowRows = many(20).map(i => ({ symbol: `F${i}`, dpi_pct: 50, buy_ratio: 1, signal: 'Buy', net_buy_volume: 1, dollar_effective_volume: 1, five_day_pct: 1, last_price: 1 }));
  const bigFlow = { institutional_flow: { ...FLOW.institutional_flow, market_wide: { pool_size: 100, most_bought: flowRows, most_sold: flowRows } } };
  const bigInsiders = { ...INSIDERS, transactions: many(40).map(i => txn(`2026-10-${String(1 + (i % 28)).padStart(2, '0')}`, 'AVGO', 'sell', 1e6 + i)) };
  const thelma = createThelma({ now: () => NOW, artifactsDir: lanes(t, { '13f': big, flow: bigFlow, insiders: bigInsiders }) });
  const numbers = v => (typeof v === 'number' ? 1 : v && typeof v === 'object' ? Object.values(v).reduce((n, x) => n + numbers(x), 0) : 0);
  for (const [label, read] of [['consensus', () => thelma.funds({})], ['fund', () => thelma.funds({ fund: 'wide' })], ['stock', () => thelma.funds({ symbol: 'S1' })], ['market flow', () => thelma.flow({})], ['insiders', () => thelma.insiders({})]]) {
    const r = await read();
    assert.ok(numbers(r) <= 48, `${label} carries ${numbers(r)} numbers`);
  }
});

test('the tool takes only its three views', async t => {
  const [tool] = createTools({ thelmaArtifacts: lanes(t) });
  assert.equal(tool.name, 'thelma_positioning');
  assert.equal((await tool.handler({ view: 'funds' })).mode, 'consensus');
  await assert.rejects(tool.handler({ view: 'panel' }), /view must be funds, flow or insiders/);
});
