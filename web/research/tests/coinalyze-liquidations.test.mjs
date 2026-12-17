// Coinalyze liquidations (2026-11-21): the desk's Hyperliquid liquidation feed. Responses follow the shapes in
// Coinalyze's published spec (https://api.coinalyze.net/v1/doc/): /exchanges, /future-markets and
// /liquidation-history with {symbol, history: [{t, l, s}]}.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, writeFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createCoinalyze, coinalyzeKey, createTools } from '../sources/coinalyze/coinalyze.mjs';

const NOW = Date.parse('2026-11-21T12:00:00Z'), T = NOW / 1000;
const EXCHANGES = [{ name: 'Binance', code: 'A' }, { name: 'Hyperliquid', code: 'H' }, { name: 'Bybit', code: '6' }];
const market = (symbol, exchange, base, perp = true) => ({ symbol, exchange, symbol_on_exchange: symbol.split('.')[0], base_asset: base, quote_asset: 'USD', is_perpetual: perp, margined: 'STABLE' });
const MARKETS = [market('BTCUSD_PERP.H', 'H', 'BTC'), market('ETHUSD_PERP.H', 'H', 'ETH'), market('BTCUSDT_PERP.A', 'A', 'BTC'), market('BTCUSDT_PERP.6', '6', 'BTC'), market('BTCUSD_250328.A', 'A', 'BTC', false)];
// BTCUSD_PERP.H has none: Coinalyze lists Hyperliquid markets but leaves them out of its liquidation history (measured 2026-11-21).
const HISTORY = { 'BTCUSDT_PERP.A': [{ t: T - 3600, l: 2_000_000, s: 1_000_000 }], 'BTCUSDT_PERP.6': [{ t: T - 3600, l: 0, s: 300_000 }] };

function stub({ status = 200, retryAfter } = {}) {
  const calls = [];
  const fetchImpl = async (url, init) => {
    calls.push({ url: new URL(url), key: init.headers.api_key });
    if (status !== 200) return new Response('{"message":"x"}', { status, headers: retryAfter ? { 'retry-after': String(retryAfter) } : {} });
    const u = new URL(url);
    const body = u.pathname.endsWith('/exchanges') ? EXCHANGES : u.pathname.endsWith('/future-markets') ? MARKETS
      : u.searchParams.get('symbols').split(',').filter(symbol => HISTORY[symbol]).map(symbol => ({ symbol, history: HISTORY[symbol] }));
    return new Response(JSON.stringify(body), { status: 200 });
  };
  return { fetchImpl, calls };
}

test('a named venue reads only its perpetual, in USD, with long and short totals and the largest bar', async () => {
  const s = stub(), r = await createCoinalyze({ fetchImpl: s.fetchImpl, now: () => NOW, apiKey: 'k' }).liquidations({ coin: 'btc', venue: 'Bybit' });
  const read = s.calls.find(c => c.url.pathname.endsWith('/liquidation-history')).url.searchParams;
  assert.deepEqual([read.get('symbols'), read.get('convert_to_usd'), read.get('interval')], ['BTCUSDT_PERP.6', 'true', '1hour']);
  assert.deepEqual([r.venue, r.long_usd, r.short_usd, r.long_share_pct], ['Bybit', 0, 300_000, 0]);
});

test('Hyperliquid, listed by Coinalyze with no liquidation bars, is no data, never zero liquidations', async () => {
  const r = await createCoinalyze({ fetchImpl: stub().fetchImpl, now: () => NOW, apiKey: 'k' }).liquidations({ coin: 'BTC', venue: 'hyperliquid' });
  assert.equal(r.covered, false);
  assert.equal(r.long_usd, undefined, 'no total is given');
  assert.deepEqual(r.no_data_venues, ['Hyperliquid BTCUSD_PERP']);
  assert.match(r.note, /no data, not zero/);
});

test('by default every perpetual of the coin is read, largest venues first, summed per bar; silent markets are named, dated futures left out', async () => {
  const s = stub(), r = await createCoinalyze({ fetchImpl: s.fetchImpl, now: () => NOW, apiKey: 'k' }).liquidations({ coin: 'BTC' });
  assert.equal(s.calls.at(-1).url.searchParams.get('symbols'), 'BTCUSDT_PERP.A,BTCUSDT_PERP.6,BTCUSD_PERP.H', 'Binance and Bybit before Hyperliquid');
  assert.deepEqual(r.rows.at(-1), { time: T - 3600, long_usd: 2_000_000, short_usd: 1_300_000 });
  assert.deepEqual(r.venues.map(v => [v.venue, v.long_usd, v.short_usd]), [['Binance', 2_000_000, 1_000_000], ['Bybit', 0, 300_000]]);
  assert.deepEqual(r.no_data_venues, ['Hyperliquid BTCUSD_PERP']);
  assert.deepEqual(r.largest, { time: T - 3600, long_usd: 2_000_000, short_usd: 1_300_000 });
});

test('the market cap spans venues: at most two markets each, USDT-margined first', async () => {
  const many = [...['A', '6', 'K'].flatMap(code => ['USDC', 'USD', 'USDT', 'BUSD'].map(q => market(`BTC${q}_PERP.${code}`, code, 'BTC')))];
  const exchanges = [...EXCHANGES, { name: 'OKX', code: 'K' }], calls = [];
  const fetchImpl = async url => { const u = new URL(url); calls.push(u); return new Response(JSON.stringify(u.pathname.endsWith('/exchanges') ? exchanges : u.pathname.endsWith('/future-markets') ? many : []), { status: 200 }); };
  await createCoinalyze({ fetchImpl, now: () => NOW, apiKey: 'k' }).liquidations({ coin: 'BTC' });
  assert.deepEqual(calls.at(-1).searchParams.get('symbols').split(','), ['BTCUSDT_PERP.A', 'BTCUSD_PERP.A', 'BTCUSDT_PERP.6', 'BTCUSD_PERP.6', 'BTCUSDT_PERP.K', 'BTCUSD_PERP.K'], 'Binance, Bybit and OKX all read');
});

test('an intraday read is held to the bars Coinalyze keeps; daily reaches back as far as asked', async () => {
  const s = stub(), c = createCoinalyze({ fetchImpl: s.fetchImpl, now: () => NOW, apiKey: 'k' });
  await c.liquidations({ coin: 'BTC', interval: '1min', hours: 24 * 30 });
  const minute = s.calls.at(-1).url.searchParams;
  assert.equal(Number(minute.get('to')) - Number(minute.get('from')), 1500 * 60, 'one-minute bars: about 1,500 minutes, not 30 days');
  await c.liquidations({ coin: 'BTC', interval: 'daily', hours: 24 * 730 });
  const daily = s.calls.at(-1).url.searchParams;
  assert.equal(Number(daily.get('to')) - Number(daily.get('from')), 730 * 86400);
});

test('a coin the venue does not list is an answer, not an error', async () => {
  const r = await createCoinalyze({ fetchImpl: stub().fetchImpl, now: () => NOW, apiKey: 'k' }).liquidations({ coin: 'DOGE' });
  assert.equal(r.covered, false);
  assert.match(r.note, /no DOGE perpetual/);
});

test('the market lists are read once and shared across reads', async () => {
  const s = stub(), c = createCoinalyze({ fetchImpl: s.fetchImpl, now: () => NOW, apiKey: 'k' });
  await c.liquidations({ coin: 'BTC' }); await c.liquidations({ coin: 'ETH' });
  assert.equal(s.calls.filter(x => x.url.pathname.endsWith('/future-markets')).length, 1);
});

test('a 429 honours Retry-After: no request is sent until it passes', async () => {
  let t = NOW;
  const limited = stub({ status: 429, retryAfter: 30 }), c = createCoinalyze({ fetchImpl: limited.fetchImpl, now: () => t, apiKey: 'k' });
  await assert.rejects(c.liquidations({ coin: 'BTC' }), /wait 30 s/);
  const sent = limited.calls.length;
  await assert.rejects(c.liquidations({ coin: 'BTC' }), /rate limit: wait 30 s/);
  assert.equal(limited.calls.length, sent, 'nothing sent during the cooldown');
});

test('without a key nothing is sent; a rejected key says so', async () => {
  const s = stub();
  await assert.rejects(createCoinalyze({ fetchImpl: s.fetchImpl, apiKey: null }).liquidations({}), /needs an API key/);
  assert.equal(s.calls.length, 0);
  await assert.rejects(createCoinalyze({ fetchImpl: stub({ status: 401 }).fetchImpl, apiKey: 'bad' }).liquidations({}), /rejected the API key/);
});

test('the key comes from the environment, else the research home\'s secrets file, and is never in the result', async t => {
  const home = mkdtempSync(join(tmpdir(), 'coinalyze-'));
  t.after(() => rmSync(home, { recursive: true, force: true }));
  mkdirSync(join(home, 'secrets'));
  writeFileSync(join(home, 'secrets', 'coinalyze-api-key'), 'file-key\n');
  assert.equal(coinalyzeKey({ RESEARCH_HOME: home }), 'file-key');
  assert.equal(coinalyzeKey({ RESEARCH_HOME: home, COINALYZE_API_KEY: 'env-key' }), 'env-key');
  const s = stub(), [tool] = createTools({ fetchImpl: s.fetchImpl, env: { RESEARCH_HOME: home } });
  const r = await tool.handler({ coin: 'BTC' });
  assert.equal(s.calls[0].key, 'file-key', 'sent as the api_key header');
  assert.ok(!JSON.stringify(r).includes('file-key'));
});

test('daily BTC liquidations on Binance, Bybit and OKX are catalog series: one side each, the running day left out', async () => {
  const { CATALOG } = await import('../series/catalog.mjs');
  const day = Math.floor(T / 86400) * 86400, asked = [];
  const r = { coinalyze: async a => { asked.push(a); return { covered: true, observed_at: T, rows: [{ time: day - 86400, long_usd: 9e6, short_usd: 1e6 }, { time: day, long_usd: 5e5, short_usd: 0 }] }; } };
  const longs = await CATALOG.BTC_LIQ_LONG.read(r, { days: 30 }), shorts = await CATALOG.BTC_LIQ_SHORT.read(r, { days: 30 });
  assert.deepEqual(asked[0], { coin: 'BTC', venue: 'binance,bybit,okx', interval: 'daily', hours: 720 });
  assert.deepEqual(longs.rows, [{ time: day - 86400, close: 9e6 }], 'today is still running');
  assert.deepEqual(shorts.rows, [{ time: day - 86400, close: 1e6 }]);
  await assert.rejects(CATALOG.BTC_LIQ_LONG.read({ coinalyze: async () => ({ covered: false, note: 'Coinalyze lists no BTC perpetual on hyperliquid.' }) }, { days: 5 }), /lists no BTC perpetual/);
});
