// Perpetuals flow: Hyperliquid, Backpack and OKX readers with their HTTP APIs faked (the only external seam), the
// Hyperliquid feed with a fake WebSocket, and the tools that route a venue to its reader.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createHyperliquidPerps, checkCoin } from '../../research/sources/hyperliquid-perps/hyperliquid-perps.mjs';
import { createBackpackPerps, backpackSymbol } from '../../research/sources/backpack-perps/backpack-perps.mjs';
import { createOkxLiquidations, okxUnderlying } from '../../research/sources/okx-liquidations/okx-liquidations.mjs';
import { researchTools } from '../research-mcp.mjs';

const NOW = Date.UTC(2026, 10, 8, 12);
const ok = body => ({ ok: true, status: 200, json: async () => body });

function hyperliquid() {
  const calls = [];
  const fetchImpl = async (url, init) => {
    const body = JSON.parse(init.body); calls.push(body);
    if (body.type === 'recentTrades') return ok([
      { coin: 'BTC', side: 'B', px: '100000', sz: '0.5', time: NOW - 2000 },
      { coin: 'BTC', side: 'A', px: '99990', sz: '0.1', time: NOW - 1000 },
      { coin: 'BTC', side: 'B', px: '100010', sz: '0.2', time: NOW - 3000 }]);
    if (body.type === 'fundingHistory') return ok([0.00002, 0.00001, -0.00001].map((r, i) => ({ coin: 'BTC', fundingRate: String(r), premium: '0.0001', time: NOW - (3 - i) * 3600_000 })));
    if (body.type === 'predictedFundings') return ok([['ETH', []], ['BTC', [['BinPerp', { fundingRate: '0.0001', nextFundingTime: NOW + 3600_000, fundingIntervalHours: 8 }], ['HlPerp', { fundingRate: '0.0000125', nextFundingTime: NOW + 600_000, fundingIntervalHours: 1 }], ['BybitPerp', null]]]]);
    if (body.type === 'metaAndAssetCtxs') return ok([{ universe: [{ name: 'ETH' }, { name: 'BTC' }] }, [{ openInterest: '1', markPx: '3000' }, { openInterest: '42000', markPx: '100000', oraclePx: '100020', midPx: '100005', premium: '-0.0002', funding: '0.0000125', dayNtlVlm: '2500000000', prevDayPx: '98000' }]]);
    return { ok: false, status: 422, json: async () => ({}) };
  };
  return { hl: createHyperliquidPerps({ fetchImpl, now: () => NOW, WebSocketImpl: FakeSocket }), calls };
}

class FakeSocket {
  static last = null;
  constructor(url) { this.url = url; this.sent = []; this.closed = false; FakeSocket.last = this; }
  send(m) { this.sent.push(JSON.parse(m)); }
  close() { this.closed = true; this.onclose?.(); }
  push(m) { this.onmessage?.({ data: JSON.stringify(m) }); }
}

test('Hyperliquid trades: newest first, aggressor side, notional split and VWAP', async () => {
  const { hl } = hyperliquid();
  const r = await hl.trades({ coin: 'btc' });
  assert.equal(r.symbol, 'BTC');
  assert.deepEqual(r.trades.map(t => t.side), ['sell', 'buy', 'buy'], 'B is a buy aggressor, A a sell; newest first');
  assert.equal(r.buy_notional, 50000 + 20002);
  assert.equal(r.sell_notional, 9999);
  assert.equal(r.vwap, Math.round((100000 * 0.5 + 99990 * 0.1 + 100010 * 0.2) / 0.8 * 100) / 100);
});

test('Hyperliquid funding: hourly history in time order, the mean annualized over 8760 payments, and predicted rates per venue', async () => {
  const { hl, calls } = hyperliquid();
  const r = await hl.funding({ coin: 'BTC', days: 3 });
  assert.equal(calls.find(c => c.type === 'fundingHistory').startTime, NOW - 3 * 86400_000);
  assert.deepEqual(r.history.map(h => h.rate), [0.00002, 0.00001, -0.00001]);
  assert.equal(r.current.rate, -0.00001);
  assert.equal(r.mean_annualized, Math.round((0.00002 / 3) * 8760 * 1e6) / 1e6);
  assert.deepEqual(r.predicted.map(v => [v.venue, v.annualized]), [['Binance', Math.round(0.0001 * 1095 * 1e6) / 1e6], ['Hyperliquid', Math.round(0.0000125 * 8760 * 1e6) / 1e6]], 'Binance pays every 8 hours, so 1095 times a year; a venue with no data is dropped');
});

test('Hyperliquid open interest: finds the coin by name in the universe and values it at mark', async () => {
  const { hl } = hyperliquid();
  const r = await hl.openInterest({ coin: 'BTC' });
  assert.equal(r.open_interest, 42000);
  assert.equal(r.open_interest_usd, 42000 * 100000);
  assert.equal(r.oracle_price, 100020);
  await assert.rejects(hl.openInterest({ coin: 'DOGE' }), /lists no perpetual DOGE/);
});

test('coin and symbol checks refuse anything that is not a market name', () => {
  assert.equal(checkCoin('xyz:gold'), 'xyz:GOLD');
  assert.throws(() => checkCoin('BTC/../x'), /Hyperliquid perpetual/);
  assert.equal(backpackSymbol('sol'), 'SOL_USDC_PERP');
  assert.equal(backpackSymbol('BTC_USDC'), 'BTC_USDC_PERP');
  assert.throws(() => backpackSymbol('BTC&limit=1'), /Backpack perpetual/);
  assert.equal(okxUnderlying('eth'), 'ETH-USDT');
  assert.throws(() => okxUnderlying('ETH-USDT&x=1'), /underlying/);
});

test('the Hyperliquid feed subscribes, counts what arrives, and stops on request or when idle', async () => {
  let now = NOW;
  const hl = createHyperliquidPerps({ fetchImpl: async () => ok([]), now: () => now, WebSocketImpl: FakeSocket, idleMs: 60_000 });
  const started = hl.feed.start({ coin: 'eth' });
  assert.equal(started.running, true);
  const socket = FakeSocket.last;
  socket.onopen();
  assert.deepEqual(socket.sent, [{ method: 'subscribe', subscription: { type: 'trades', coin: 'ETH' } }]);
  socket.push({ channel: 'trades', data: [{ side: 'B', px: '3000', sz: '2', time: NOW }, { side: 'A', px: '2999', sz: '1', time: NOW + 1000 }] });
  socket.push({ channel: 'subscriptionResponse', data: {} });
  const read = hl.feed.read({ coin: 'ETH' });
  assert.equal(read.messages, 1, 'only trade messages count');
  assert.equal(read.trades_seen, 2);
  assert.equal(read.buy_notional, 6000);
  assert.equal(read.last_price, 2999);
  assert.equal(hl.feed.start({ coin: 'ETH' }).trades_seen, 2, 'a second start reuses the running feed');
  const stopped = hl.feed.stop({ coin: 'ETH' });
  assert.equal(stopped.stopped, true);
  assert.equal(socket.closed, true);
  assert.equal(hl.feed.read({ coin: 'ETH' }).running, false);
  hl.close();
});

test('Backpack: maker flag gives the aggressor, funding interval is inferred and annualized, open interest read', async () => {
  const fetchImpl = async url => {
    if (url.includes('/trades')) return ok([{ isBuyerMaker: true, price: '100', quantity: '2', quoteQuantity: '200', timestamp: NOW - 1000 }, { isBuyerMaker: false, price: '101', quantity: '1', quoteQuantity: '101', timestamp: NOW }]);
    if (url.includes('/fundingRates')) return ok([{ fundingRate: '0.0001', intervalEndTimestamp: '2026-11-08T08:00:00' }, { fundingRate: '0.0003', intervalEndTimestamp: '2026-11-08T00:00:00' }]);
    if (url.includes('/openInterest')) return ok([{ openInterest: '519.1', symbol: 'BTC_USDC_PERP', timestamp: NOW }]);
    return { ok: false, status: 404, json: async () => ({}) };
  };
  const bp = createBackpackPerps({ fetchImpl, now: () => NOW });
  const t = await bp.trades({ symbol: 'BTC' });
  assert.deepEqual(t.trades.map(x => x.side), ['buy', 'sell'], 'a buyer-maker fill was sold into');
  assert.equal(t.sell_notional, 200);
  const f = await bp.funding({ symbol: 'BTC' });
  assert.equal(f.interval_hours, 8);
  assert.equal(f.current.rate, 0.0001);
  assert.equal(f.mean_annualized, Math.round(0.0002 * 1095 * 1e6) / 1e6);
  assert.equal((await bp.openInterest({ symbol: 'BTC' })).open_interest, 519.1);
});

test('OKX liquidations: sizes converted with the contract value, sides totalled, an OKX error code surfaces', async () => {
  const seen = [];
  const fetchImpl = async url => {
    seen.push(url);
    if (url.includes('/instruments')) return ok({ code: '0', data: [{ instId: 'BTC-USDT-SWAP', ctVal: '0.01' }] });
    if (url.includes('uly=BAD-USDT')) return ok({ code: '51001', msg: 'Instrument ID does not exist', data: [] });
    return ok({ code: '0', data: [{ instId: 'BTC-USDT-SWAP', details: [{ bkPx: '100000', sz: '50', side: 'sell', posSide: 'long', ts: String(NOW - 5000) }, { bkPx: '101000', sz: '10', side: 'buy', posSide: 'short', ts: String(NOW) }] }] });
  };
  const okx = createOkxLiquidations({ fetchImpl, now: () => NOW });
  const r = await okx.liquidations({ underlying: 'BTC' });
  assert.equal(r.liquidations[0].position, 'short');
  assert.equal(r.liquidations[1].size_base, 0.5);
  assert.equal(r.long_notional, 50000);
  assert.equal(r.short_notional, 10100);
  await okx.liquidations({ underlying: 'BTC' });
  assert.equal(seen.filter(u => u.includes('/instruments')).length, 1, 'contract value is read once per instrument');
  await assert.rejects(okx.liquidations({ underlying: 'BAD' }), /Instrument ID does not exist/);
});

test('the tools route each venue to its reader and the feed tool holds one feed', async () => {
  const { hl } = hyperliquid();
  const bpCalls = [];
  const backpackPerps = { trades: async a => (bpCalls.push(a), { kind: 'perp_trades', venue: 'backpack' }), funding: async a => (bpCalls.push(a), {}), openInterest: async a => (bpCalls.push(a), {}) };
  const tools = researchTools({}, {}, { hyperliquidPerps: hl, backpackPerps, okxLiquidations: { liquidations: async a => ({ kind: 'liquidations', a }) } });
  const call = (name, args) => tools.find(t => t.name === name).handler(args);
  assert.equal((await call('get_trades', { symbol: 'BTC' })).venue, 'hyperliquid', 'Hyperliquid is the default venue');
  await call('get_trades', { venue: 'backpack', symbol: 'SOL', limit: 5 });
  assert.deepEqual(bpCalls[0], { venue: 'backpack', symbol: 'SOL', limit: 5 });
  assert.equal((await call('get_open_interest', { symbol: 'BTC' })).open_interest_usd, 42000 * 100000);
  const started = await call('watch_feed', { action: 'start', symbol: 'BTC' });
  assert.equal(started.running, true);
  assert.equal((await call('watch_feed', { action: 'stop', symbol: 'BTC' })).stopped, true);
  hl.close();
});
