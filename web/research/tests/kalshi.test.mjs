// Kalshi reader and the Polymarket–Kalshi pair, through their public functions. Fetch is the only external seam and
// is faked with a small routed fixture of Kalshi's real response shapes.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createKalshi } from '../sources/kalshi/kalshi.mjs';
import { createVenuePair } from '../core/venue-pair.mjs';

const NOW = Date.UTC(2026, 10, 8, 12);
const json = (body, status = 200, headers = {}) => ({ ok: status === 200, status, headers: { get: k => headers[k.toLowerCase()] ?? null }, json: async () => body });
const market = (ticker, outcome, bid, ask) => ({ ticker, event_ticker: 'KXFEDDECISION-26DEC', title: `Will the Fed ${outcome}?`, yes_sub_title: outcome, status: 'active', yes_bid_dollars: bid, yes_ask_dollars: ask, last_price_dollars: ask, volume_24h_fp: '25337.17', rules_primary: `If the Federal Reserve does a ${outcome} on December 09, 2026, then the market resolves to Yes.` });
const SERIES = [
  { ticker: 'KXFEDDECISION', title: 'Fed meeting', category: 'Economics', tags: ['Fed'] },
  { ticker: 'KXCBDCOLOMBIA', title: 'Colombia rate decision', category: 'Economics', tags: [] },
  { ticker: 'KXCBDNORWAY', title: 'Norway rate decision', category: 'Economics', tags: [] },
  { ticker: 'KXSCOTUSCASE', title: 'Federal sentencing guideline commentary', category: 'Politics', tags: [] },
  { ticker: 'KXNFLGAME', title: 'NFL game winner', category: 'Sports', tags: [] },
];
function kalshiFixture({ limitOnce = false } = {}) {
  const calls = [];
  let limited = !limitOnce;
  const fetchImpl = async url => {
    const path = url.replace('https://api.elections.kalshi.com/trade-api/v2', '');
    calls.push(path);
    if (!limited) { limited = true; return json({}, 429, { 'retry-after': '0' }); }
    if (path === '/series') return json({ series: SERIES });
    if (path.startsWith('/events?series_ticker=KXFEDDECISION')) return json({ events: [{ event_ticker: 'KXFEDDECISION-26DEC', series_ticker: 'KXFEDDECISION', title: 'Fed decision in Dec 2026?', sub_title: 'On Dec 9, 2026', mutually_exclusive: true, strike_date: '2026-12-09' }] });
    if (path.startsWith('/events?series_ticker=')) return json({ events: [{ event_ticker: 'OTHER-26DEC', series_ticker: 'X', title: 'Rate decision in December', sub_title: '' }] });
    if (path.startsWith('/markets?event_ticker=KXFEDDECISION-26DEC')) return json({ markets: [market('KXFEDDECISION-26DEC-H0', 'Fed maintains rate', '0.2200', '0.2300'), market('KXFEDDECISION-26DEC-H25', 'Hike 25bps', '0.7600', '0.7700')] });
    if (path.startsWith('/markets?event_ticker=')) return json({ markets: [] });
    if (path === '/markets/KXFEDDECISION-26DEC-H25/orderbook') return json({ orderbook_fp: { yes_dollars: [['0.7500', '100.00'], ['0.7600', '38599.93']], no_dollars: [['0.2300', '249868.29'], ['0.2200', '500.00']] } });
    if (path === '/markets/KXFEDDECISION-26DEC-H25') return json({ market: market('KXFEDDECISION-26DEC-H25', 'Hike 25bps', '0.7600', '0.7700') });
    if (path === '/events/KXFEDDECISION-26DEC') return json({ event: { event_ticker: 'KXFEDDECISION-26DEC', series_ticker: 'KXFEDDECISION' }, markets: [] });
    if (path.startsWith('/series/KXFEDDECISION/markets/KXFEDDECISION-26DEC-H25/candlesticks')) return json({ candlesticks: [
      { end_period_ts: 1794027600, price: { close_dollars: '0.7700' }, yes_bid: { close_dollars: '0.7600' }, yes_ask: { close_dollars: '0.7700' }, volume_fp: '10.00' },
      { end_period_ts: 1793941200, price: {}, yes_bid: { close_dollars: '0.6400' }, yes_ask: { close_dollars: '0.6600' }, volume_fp: '0.00' },
      { end_period_ts: 1793854800, price: {}, yes_bid: {}, yes_ask: {}, volume_fp: '0.00' },
    ] });
    return json({}, 404);
  };
  return { kalshi: createKalshi({ fetchImpl, now: () => NOW, sleep: async () => {} }), calls };
}

test('search finds the Fed decision through its series: rare words weigh more, short words match whole words', async () => {
  const { kalshi, calls } = kalshiFixture();
  const out = await kalshi.search({ query: 'fed decision dec 2026', limit: 3 });
  assert.equal(out.series[0].ticker, 'KXFEDDECISION', 'the Fed series leads, not every central bank\'s rate decision');
  assert.ok(!out.series.some(x => x.ticker === 'KXSCOTUSCASE'), 'a three-letter word matches whole words: "fed" is not "Federal"');
  assert.deepEqual(out.events.map(e => e.event_ticker), ['KXFEDDECISION-26DEC'], 'only the event matching every word is returned');
  assert.deepEqual(out.events[0].markets.map(m => [m.outcome, m.midpoint]), [['Hike 25bps', 0.765], ['Fed maintains rate', 0.225]], 'markets sorted by price, with midpoints');
  assert.match(out.events[0].markets[0].rules, /resolves to Yes/);
  assert.equal(calls.filter(c => c.startsWith('/events?series_ticker=')).length, 3, 'events are read for the top three series only');
});

test('a book derives Yes asks from No bids, and a rate limit is retried', async () => {
  const { kalshi, calls } = kalshiFixture({ limitOnce: true });
  const book = await kalshi.book({ ticker: 'kxfeddecision-26dec-h25' });
  assert.equal(calls.length, 3, 'one 429, then the book and the market');
  assert.deepEqual(book.bids.map(l => l.price), [0.76, 0.75]);
  assert.deepEqual(book.asks.map(l => [l.price, l.size]), [[0.77, 249868.29], [0.78, 500]], 'a No bid at 23¢ is a Yes offer at 77¢');
  assert.equal(book.midpoint, 0.765);
  assert.equal(book.spread, 0.01);
  await assert.rejects(kalshi.book({ ticker: 'not a ticker!' }), /Kalshi ticker/);
});

test('history uses the last trade, or the midpoint when a period had none, and drops periods with neither', async () => {
  const { kalshi } = kalshiFixture();
  const out = await kalshi.history({ ticker: 'KXFEDDECISION-26DEC-H25', days: 30 });
  assert.deepEqual(out.rows.map(r => [r.price, r.basis]), [[0.65, 'midpoint'], [0.77, 'trade']]);
  assert.match(out.note, /bid\/ask midpoint for the 1 period without a trade/);
});

// One-minute periods (2026-11-09): a market opened today has a single hourly period, so its hover line reads minutes.
test('a one-minute history asks for one-minute periods over a day at most, and says so', async () => {
  const { kalshi, calls } = kalshiFixture();
  const out = await kalshi.history({ ticker: 'KXFEDDECISION-26DEC-H25', interval: '1m', days: 30 });
  const end = Math.floor(NOW / 1000);
  assert.ok(calls.includes(`/series/KXFEDDECISION/markets/KXFEDDECISION-26DEC-H25/candlesticks?start_ts=${end - 86400}&end_ts=${end}&period_interval=1`), `one day of one-minute periods was asked for:\n${calls.join('\n')}`);
  assert.equal(out.interval, '1m');
  assert.match(out.note, /^Close price per minute/);
});

test('a venue pair compares both books at the same moments and carries both rules', async () => {
  const { kalshi } = kalshiFixture();
  const gamma = async url => { assert.match(url, /clob_token_ids=123/); return json([{ question: 'Will the Fed increase rates by 25 bps after the December 2026 meeting?', clobTokenIds: '["123","456"]', outcomes: '["Yes","No"]', description: 'Resolves Yes if the upper bound rises 25 bps.' }]); };
  const pair = createVenuePair({ kalshi, fetchImpl: gamma, now: () => NOW,
    polymarketBook: async () => ({ best_bid: 0.75, best_ask: 0.77, midpoint: 0.76, observed_at: NOW / 1000 }),
    // Hourly prices: one an hour before the first Kalshi close, one three days before the second (too old to pair).
    polymarketHistory: async () => ({ rows: [{ time: 1793941200 - 3600, price: 0.66 }, { time: 1794027600 - 3 * 86400, price: 0.5 }] }) });
  const out = await pair.compare({ polymarket_token_id: '123', kalshi_ticker: 'KXFEDDECISION-26DEC-H25', days: 30 });
  assert.equal(out.venues[0].outcome, 'Yes');
  assert.match(out.venues[0].rules, /upper bound/);
  assert.match(out.venues[1].rules, /resolves to Yes/);
  assert.equal(out.gap_pp, 0.5, 'Kalshi 76.5¢ minus Polymarket 76¢');
  assert.deepEqual(out.history.map(r => [r.polymarket, r.kalshi]), [[0.66, 0.65]]);
  assert.equal(out.history.length, 1, 'each Kalshi close is paired with the latest Polymarket price within a day before it; older prices are not carried forward');
  await assert.rejects(pair.compare({ polymarket_token_id: 'abc', kalshi_ticker: 'KXFEDDECISION-26DEC-H25' }), /outcome token id/);
});

// Review, 2026-11-12: the model called compare_prediction_venues first with guessed ids, and the failure gave it no way
// forward. A pair that cannot be looked up now names the tools that find both ids.
test('a pair lookup that fails names the tools that find the ids', async () => {
  const { kalshi } = kalshiFixture();
  const find = /search_polymarket[\s\S]*search_kalshi[\s\S]*divergence_scan/;
  const pair = createVenuePair({ kalshi: { ...kalshi, book: async () => { throw new Error('Kalshi has no market KXNOPE'); } }, fetchImpl: async () => json([{ question: 'Q', clobTokenIds: '["123"]', outcomes: '["Yes"]' }]), now: () => NOW,
    polymarketBook: async () => ({ best_bid: 0.5, best_ask: 0.52, midpoint: 0.51 }), polymarketHistory: async () => ({ rows: [] }) });
  await assert.rejects(pair.compare({ polymarket_token_id: 'fed-december-cut', kalshi_ticker: 'KXFED' }), find, 'a guessed slug');
  await assert.rejects(pair.compare({ polymarket_token_id: '123', kalshi_ticker: 'KXNOPE' }), e => /Kalshi has no market KXNOPE/.test(e.message) && find.test(e.message), 'an unknown ticker keeps its own reason too');
});
