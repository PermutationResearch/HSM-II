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
