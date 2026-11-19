// Bybit and Binance funding (2026-11-13: "Missing · Bybit · get_funding(venue: bybit...)"): get_funding read Hyperliquid
// and Backpack only, so a premium-vs-Bybit question could only end incomplete. Both venues' public funding history now
// reads through get_funding, and the incomplete receipt's resume call becomes one the tool accepts. Fake responses.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createCexFunding, usdtPerp } from '../sources/cex-funding/cex-funding.mjs';
import { sourceTools } from '../core/source-tools.mjs';
import { turnRemainder } from '../learning/venue-coverage.mjs';

const NOW = Date.parse('2026-11-13T00:00:00Z'), t = h => NOW - h * 3600_000;
const fetchImpl = async url => new Response(JSON.stringify(String(url).includes('bybit')
  ? { retCode: 0, result: { list: [{ fundingRate: '0.0001', fundingRateTimestamp: String(t(0)) }, { fundingRate: '0.00005', fundingRateTimestamp: String(t(8)) }, { fundingRate: '0.00003', fundingRateTimestamp: String(t(16)) }] } }
  : [{ fundingTime: t(16), fundingRate: '0.00002' }, { fundingTime: t(8), fundingRate: '0.00004' }, { fundingTime: t(0), fundingRate: '0.00009' }]), { status: 200 });

test('each venue reads its realized funding, oldest first, with its own interval and the annualized mean', async () => {
  assert.equal(usdtPerp('btc'), 'BTCUSDT');
  assert.equal(usdtPerp('ETH-PERP'), 'ETHUSDT');
  const f = createCexFunding({ fetchImpl, now: () => NOW });
  const bybit = await f.funding({ venue: 'bybit', symbol: 'BTC' });
  assert.deepEqual(bybit.history.map(r => r.rate), [0.00003, 0.00005, 0.0001]);
  assert.equal(bybit.interval_hours, 8);
  assert.equal(bybit.mean_annualized, Math.round(0.00006 * 1095 * 1e6) / 1e6);
  assert.equal(bybit.venue, 'bybit');
  const binance = await f.funding({ venue: 'binance', symbol: 'BTC' });
  assert.equal(binance.current.rate, 0.00009);
  await assert.rejects(f.funding({ venue: 'okx', symbol: 'BTC' }), /bybit or binance/);
});

test('get_funding takes bybit and binance, and the receipt\'s resume call is now one it accepts', async () => {
  const calls = [], cexFunding = { funding: async a => { calls.push(a); return { kind: 'perp_funding', venue: a.venue }; } };
  const tool = sourceTools({ cexFunding }).find(x => x.name === 'get_funding');
  assert.deepEqual(tool.inputSchema.properties.venue.enum, ['hyperliquid', 'backpack', 'bybit', 'binance']);
  await tool.handler({ venue: 'bybit', symbol: 'BTC', days: 7 });
  assert.deepEqual(calls[0], { venue: 'bybit', symbol: 'BTC', days: 7 });
  const r = turnRemainder({ question: 'Do the Hyperliquid premium and the Bybit lag persist?', reads: [{ tool: 'get_funding', args: { venue: 'hyperliquid', symbol: 'BTC', days: 7 }, payload: { venue: 'hyperliquid', observed_at: NOW / 1000 } }], schemas: { get_funding: tool.inputSchema } });
  assert.deepEqual(r.missing[0], { venue: 'bybit', tool: 'get_funding', args: { venue: 'bybit', symbol: 'BTC', days: 7 }, as_of: new Date(NOW).toISOString() });
});


function pagedFunding(venue, times, requests) {
  return async url => {
    const u = new URL(url), start = Number(u.searchParams.get('startTime')), end = Number(u.searchParams.get('endTime') ?? NOW);
    requests.push({ start, end });
    const matching = times.filter(time => time >= start && time <= end);
    const page = venue === 'bybit' ? matching.slice().reverse().slice(0, 200) : matching.slice(0, 1000);
    const rows = page.map(time => venue === 'bybit' ? { fundingRateTimestamp: String(time), fundingRate: '0.0001' } : { fundingTime: time, fundingRate: '0.0001' });
    return new Response(JSON.stringify(venue === 'bybit' ? { retCode: 0, result: { list: rows } } : rows));
  };
}

for (const venue of ['bybit', 'binance']) test(`${venue} reads every page inside the fixed requested window`, async () => {
  const requests = [], times = Array.from({ length: 90 * 24 + 1 }, (_, i) => NOW - 90 * 86400_000 + i * 3600_000);
  const r = await createCexFunding({ now: () => NOW, fetchImpl: pagedFunding(venue, times, requests) }).funding({ venue, symbol: 'BTC', days: 90 });
  assert.equal(r.history.length, times.length, 'a page cap cannot silently shorten the comparison window');
  assert.equal(r.current.time, NOW / 1000);
  assert.equal(r.coverage.requested_from, times[0] / 1000);
  assert.equal(r.coverage.requested_to, NOW / 1000);
  assert.equal(r.coverage.first_payment, times[0] / 1000);
  assert.equal(r.coverage.last_payment, NOW / 1000);
  assert.equal(r.coverage.pages, requests.length);
  assert.ok(requests.length > 1);
  assert.equal(r.interval_hours, 1);
  assert.equal(r.mean_annualized_pct, 87.6, 'decimal hourly rates convert to simple annual percent once');
});

test('uncertain payment intervals withhold annualization rather than assume eight hours', async () => {
  for (const hours of [[0], [0, 4, 12]]) {
    const f = createCexFunding({ now: () => NOW, fetchImpl: async () => new Response(JSON.stringify(hours.map(h => ({ fundingTime: t(h), fundingRate: '0.0001' })))) });
    const r = await f.funding({ venue: 'binance', symbol: 'BTC' });
    assert.equal(r.interval_hours, null, 'one observation or changing intervals does not establish a payment frequency');
    assert.equal(r.mean_annualized, null);
    assert.equal(r.mean_annualized_pct, null);
    assert.ok(Number.isFinite(r.mean_per_payment));
  }
});

test('null or empty source rates are not recorded as zero payments', async () => {
  const f = createCexFunding({ now: () => NOW, fetchImpl: async () => new Response(JSON.stringify([{ fundingTime: t(0), fundingRate: null }, { fundingTime: t(8), fundingRate: '' }, { fundingTime: t(16), fundingRate: '0' }])) });
  const r = await f.funding({ venue: 'binance', symbol: 'BTC' });
  assert.deepEqual(r.history, [{ time: t(16) / 1000, rate: 0 }]);
});

test('a read is held to 90 days unless the caller raises maxDays', async () => {
  const starts = [], fetchSpy = async url => { starts.push(Number(new URL(url).searchParams.get('startTime'))); return fetchImpl(url); }, f = createCexFunding({ fetchImpl: fetchSpy, now: () => NOW });
  await f.funding({ venue: 'binance', symbol: 'BTC', days: 400 });
  await f.funding({ venue: 'binance', symbol: 'BTC', days: 400, maxDays: 3650 });
  await f.funding({ venue: 'binance', symbol: 'BTC', days: 9000, maxDays: 9000 });
  assert.deepEqual(starts.map(s => (NOW - s) / 86_400_000), [90, 400, 3650], 'the default cap, a raised cap, and the ceiling on a raised cap');
});

test('Bybit open interest is paged back by endTime, in BTC for the USDT contract and USD for the coin-margined one', async () => {
  const day = 86_400_000, start = Date.parse('2026-11-13T00:00:00Z'), asked = [];
  const page = (from, n) => Array.from({ length: n }, (_, i) => ({ openInterest: String(1000 + (from - i * day) / day % 1000), timestamp: String(from - i * day) }));
  const spy = async url => { const u = new URL(url); asked.push(Object.fromEntries(u.searchParams)); const to = Number(u.searchParams.get('endTime')), first = Math.floor(to / day) * day, floor = start - 250 * day;
    return new Response(JSON.stringify({ retCode: 0, result: { list: page(first, 200).filter(x => Number(x.timestamp) >= floor) } })); };
  const f = createCexFunding({ fetchImpl: spy, now: () => NOW });
  const linear = await f.openInterest({ category: 'linear', days: 400 });
  assert.deepEqual([asked[0].category, asked[0].symbol, asked[0].intervalTime, asked[0].limit], ['linear', 'BTCUSDT', '1d', '200']);
  assert.ok(asked.length >= 2 && Number(asked[1].endTime) < Number(asked[0].endTime), 'the second page ends before the first one starts');
  assert.deepEqual([linear.rows.length, linear.unit, linear.rows[0].time, linear.rows.at(-1).time], [251, 'BTC', (start - 250 * day) / 1000, start / 1000], 'every day the venue has, once each, oldest first');
  assert.ok(linear.rows.every((r, i) => !i || r.time - linear.rows[i - 1].time === 86400));
  const inverse = await f.openInterest({ category: 'inverse', days: 30 });
  assert.deepEqual([asked.at(-1).symbol, inverse.unit, inverse.rows.length], ['BTCUSD', 'USD', 31]);
  await assert.rejects(f.openInterest({ category: 'spot' }), /category must be linear or inverse/);
  await assert.rejects(createCexFunding({ fetchImpl: async () => new Response(JSON.stringify({ retCode: 0, result: { list: [] } })), now: () => NOW }).openInterest({}), /no open interest for BTCUSDT/);
});
