// Prediction scans with fake readers: the resolution calendar from both venues, candidate pairs only where titles and
// numbers agree, the book walk for a size, and a calibration study priced before each market's close.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createPredictionScan, similarity, walkBook } from '../research/prediction-scan.mjs';

const NOW = Date.UTC(2026, 10, 8, 12);
const pm = (question, price, token) => ({ question, outcomes: [{ outcome: 'Yes', price, token_id: token }, { outcome: 'No', price: 1 - price, token_id: token + '0' }] });

const searched = [];
function scan(over = {}) {
  return createPredictionScan({
    kalshi: {
      closing: async () => ({ scanned: 3, complete: true, markets: [{ ticker: 'KXA', title: 'A', outcome: 'Yes', close_time: '2026-11-09T00:00:00Z', midpoint: 0.4, volume_24h: 900 }] }),
      search: async ({ query }) => (searched.push(query), { events: query === 'KXFED-26DEC' ? [{ markets: [{ ticker: 'KXFED-26DEC-C25', title: 'Fed decision in December', outcome: 'Cut 25bps', midpoint: 0.62 }, { ticker: 'KXFED-26DEC-H0', title: 'Fed decision in December', outcome: 'Hold', midpoint: 0.3 }] }] : [] }),
      book: async () => ({ title: 'K', bids: [{ price: 0.6, size: 100 }, { price: 0.55, size: 1000 }], asks: [{ price: 0.62, size: 50 }, { price: 0.65, size: 100 }] }),
      settled: async () => [0.9, 0.85, 0.2, 0.3, 0.7].map((p, i) => ({ ticker: `KXS-${i}`, outcome: 'x', close_time: new Date(NOW - (i + 1) * 30 * 86400_000).toISOString(), result: i === 3 ? 'yes' : p > 0.5 ? 'yes' : 'no', p })),
      history: async ({ ticker, until }) => { const p = [0.9, 0.85, 0.2, 0.3, 0.7][Number(ticker.split('-')[1])]; return { rows: [{ time: until - 3 * 86400, price: 0.5, basis: 'trade' }, { time: until - 86400 - 60, price: p, basis: 'trade' }, { time: until, price: p > 0.5 ? 0.99 : 0.01, basis: 'trade' }] }; },
    },
    polymarketGamma: {
      closing: async () => { throw new Error('Polymarket Gamma returned HTTP 503'); },
      top: async () => [{ title: 'Fed decision in December?', slug: 'fed-dec', markets: [pm('Will the Fed cut 25 bps in December?', 0.58, '111'), pm('Will the Fed hold in December?', 0.33, '222')] },
        { title: 'Bitcoin above 100000 on Friday?', slug: 'btc', markets: [pm('Bitcoin above 100000?', 0.2, '333')] },
        { title: 'Worlds 2026: Winner', slug: 'worlds', markets: [pm('Will Gen.G win Worlds 2026?', 0.4, '444')] },
        { title: 'Senate race in Mississippi', slug: 'ms', markets: [pm('Will the Republican win Mississippi?', 0.9, '555')] }],
    },
    kalshiRanking: { top: async () => ({ events: [{ event_ticker: 'KXFED-26DEC', title: 'Fed decision in December' }, { event_ticker: 'KXBTC-90K', title: 'Bitcoin above 90000 on Friday?' }, { event_ticker: 'KXSENATEMS', title: 'Mississippi Senate winner?', sub_title: '2026' }] }) },
    polymarketBook: async () => ({ market: 'P', bids: [{ price: 0.4, size: 10 }], asks: [{ price: 0.42, size: 10 }] }),
    now: () => NOW, ...over });
}

test('similarity ignores filler words and a strike must match for a pair', () => {
  assert.ok(similarity('Will the Fed cut in December?', 'Fed cut December') > 0.9);
  assert.equal(similarity('the will and', 'what who'), 0);
});

test('resolution calendar: each venue on its own, and a failing venue is reported, not silently empty', async () => {
  const r = await scan().resolutionCalendar({ hours: 48 });
  assert.equal(r.kalshi.markets[0].ticker, 'KXA');
  assert.equal(r.polymarket, null);
  assert.deepEqual(r.errors, [{ venue: 'polymarket', error: 'Polymarket Gamma returned HTTP 503' }]);
});

test('divergence scan pairs the Fed events and their outcomes, skips Bitcoin at different strikes, and marks every pair unconfirmed', async () => {
  searched.length = 0;
  const r = await scan().divergenceScan({});
  assert.ok(!searched.includes('KXBTC-90K'), 'events with different strikes are not even looked up');
  assert.equal(r.pairs.length, 1, 'the 90,000 and 100,000 Bitcoin events are different questions; "winner" and a year make no pair; a title match without a common outcome is dropped');
  const fed = r.pairs[0];
  assert.equal(fed.rules_read, false);
  const cut = fed.outcomes.find(o => o.kalshi_ticker === 'KXFED-26DEC-C25');
  assert.equal(cut.polymarket_token_id, '111');
  assert.equal(cut.gap_pp, 4, 'Kalshi 62¢ minus Polymarket 58¢');
  assert.equal(fed.outcomes.find(o => o.kalshi_ticker === 'KXFED-26DEC-H0').polymarket_token_id, '222');
});

test('book walk: average and worst price, and what the shown depth cannot fill', () => {
  assert.deepEqual(walkBook([{ price: 0.62, size: 50 }, { price: 0.65, size: 100 }], 100), { filled: 100, unfilled: 0, average_price: 0.635, worst_price: 0.65, cost: 63.5 });
  assert.equal(walkBook([{ price: 0.5, size: 10 }], 25).unfilled, 15);
});

test('liquidity check on Kalshi: spread, depth near the midpoint and slippage both ways', async () => {
  const r = await scan().liquidityCheck({ venue: 'kalshi', ticker: 'KXA', contracts: 100 });
  assert.equal(r.spread, 0.02);
  assert.equal(r.midpoint, 0.61);
  assert.deepEqual(r.depth_1c, { bids: 100, asks: 50 });
  assert.equal(r.buy_yes.average_price, 0.635);
  assert.equal(r.buy_yes.slippage_vs_mid, 0.025);
  assert.equal(r.sell_yes.average_price, 0.6);
});

test('Kalshi calibration prices each settled market a day before its close, never at the close', async () => {
  const r = await scan().kalshiCalibration({ series: 'KXS', days_before: 1, threshold: 0.6 });
  assert.equal(r.samples, 5);
  assert.deepEqual(r.rows.map(x => x.price), [0.9, 0.85, 0.2, 0.3, 0.7], 'the price a day before, not the 0.99/0.01 at close');
  assert.equal(r.threshold_rule.markets, 3);
  assert.equal(r.threshold_rule.resolved_yes, 1);
  const brier = ((0.9 - 1) ** 2 + (0.85 - 1) ** 2 + 0.2 ** 2 + (0.3 - 1) ** 2 + (0.7 - 1) ** 2) / 5;
  assert.equal(r.brier, Math.round(brier * 1e4) / 1e4);
  assert.equal(r.thin, true);
});
