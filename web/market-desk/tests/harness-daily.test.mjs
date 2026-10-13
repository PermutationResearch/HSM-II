// Weekday daily refresh -> pool discovery -> monthly momentum rebalance, with time passing during collection.
// Regressions from the 2026-09-23 live run:
//  A. discovery ran as of the tick start, so the momentum rows fetched minutes later were invisible to it.
//  B. on a restart after 16:10 the refresh and the rebalance share one tick: quotes/pools were collected before
//     discovery added pools, the picks were vetoed for missing data, and illiquid ($1k-$68k, 1-5% fee) pools and
//     GeckoTerminal 429s used up the discovery pass.
import assert from 'node:assert/strict';
import { openHarnessStore } from '../harness-store.mjs';
import { createHarness } from '../harness-runner.mjs';
import { DEFAULT_HARNESS_CONFIG } from '../harness-config.mjs';
import { USDG } from '../harness-market.mjs';
import { ny, poolState } from './harness-fixtures.mjs';

const N = 25, addr = i => `0xe${String(i).padStart(39, '0')}`, sym = i => `S${String(i).padStart(2, '0')}`;
const poolAddr = i => '0x' + String(i).padStart(2, '0').repeat(20);
const config = { ...DEFAULT_HARNESS_CONFIG, pools: [], futures_map: {},
  signals: { ...DEFAULT_HARNESS_CONFIG.signals, momentum_6_1: { ...DEFAULT_HARNESS_CONFIG.signals.momentum_6_1, top_n: 1, exclude_symbols: [] } } };
const hex64 = n => BigInt(n).toString(16).padStart(64, '0');
const ok = body => ({ ok: true, status: 200, headers: { get: () => null }, text: async () => JSON.stringify(body), json: async () => body });
const tooMany = () => ({ ok: false, status: 429, headers: { get: () => null }, text: async () => '', json: async () => ({}) });
const dep = i => ({ contractAddress: addr(i), chainId: 4663 });

/** gecko(i, attempt) -> response for token S{i}'s pool lookup. */
function scenario({ start, gecko }) {
  const env = { clock: start, lookups: {} };
  env.now = () => (env.clock += 1); // every read advances time, like real multi-minute collection
  env.fetchImpl = async url => {
    if (url.endsWith('/rhj/assets')) return ok({ assets: Array.from({ length: N }, (_, i) => ({ id: `a${i}`, tokenSymbol: sym(i), tokenName: sym(i),
      tokenDecimals: 18, status: 'ASSET_STATUS_ACTIVE', currentMultiplier: '1', pendingMultiplier: '', deployments: [dep(i)] })) });
    if (url.endsWith('/rhj/prices')) return ok({ quotes: Array.from({ length: N }, (_, i) => ({ tokenSymbol: sym(i), deployments: [dep(i)],
      bid: '99.99', ask: '100.01', currency: 'USD', isTradingHalt: false, generatedAt: new Date((env.clock - 5) * 1000).toISOString() })) });
    const daily = url.match(/chart\/(S\d\d)\?interval=1d/);
    if (daily) {
      const i = Number(daily[1].slice(1)), g = 1 - i * 0.03, n = 300, last = Math.floor(env.clock) - 3600;
      return ok({ chart: { result: [{ timestamp: Array.from({ length: n }, (_, t) => last - (n - 1 - t) * 86_400),
        indicators: { adjclose: [{ adjclose: Array.from({ length: n }, (_, t) => 100 * Math.exp(g * t / n)) }] } }] } });
    }
    if (url.includes('thelmafinance.com')) return ok({ as_of: '2026-09-22', freshness: { built_at: '2026-09-22T12:00:00Z' }, model_targets: { rows: [] } });
    const pools = url.match(/tokens\/(0x[0-9a-f]{40})\/pools/);
    if (pools) {
      const i = Array.from({ length: N }, (_, k) => addr(k)).indexOf(pools[1]);
      env.lookups[i] = (env.lookups[i] ?? 0) + 1;
      return gecko(i, env.lookups[i]);
    }
    throw new Error(`unexpected fetch ${url}`);
  };
  env.rpc = async calls => calls.map(c => {
    if (c.method === 'eth_getBlockByNumber') return { timestamp: '0x' + Math.floor(env.clock).toString(16), number: '0x10' };
    const i = Array.from({ length: N }, (_, k) => poolAddr(k)).indexOf(c.params[0].to);
    const s = poolState({ mid: 100, usdReserve: 20_000_000, token: addr(Math.max(i, 0)) }), data = c.params[0].data;
    return data === '0x3850c7bd' ? '0x' + hex64(s.sqrt_price_x96) : data === '0x1a686502' ? '0x' + hex64(s.liquidity)
      : data === '0xddca3f43' ? '0x' + hex64(500) : data === '0x7706ba52' ? '0x' + hex64(0) : null;
  });
  return env;
}
const geckoPool = (i, reserve) => ok({ data: [{ attributes: { address: poolAddr(i), reserve_in_usd: String(reserve) },
  relationships: { base_token: { data: { id: `robinhood_${addr(i)}` } }, quote_token: { data: { id: `robinhood_${USDG}` } } } }] });

// A. Refresh at 16:06, rebalance at 16:11 (separate ticks).
{
  const env = scenario({ start: ny('2026-09-22T16:06'), gecko: i => (i === 0 ? geckoPool(0, 5_000_000) : ok({ data: [] })) });
  const store = openHarnessStore(':memory:');
  const harness = createHarness({ config, store, fetchImpl: env.fetchImpl, rpc: env.rpc, now: env.now, log: () => {}, paceMs: 0 });
  let t = await harness.tick();
  assert.equal(store.getState('last_daily_date'), '2026-09-22');
  assert.deepEqual(store.getState('discovered_pools', []).map(p => p.symbol), ['S00'], 'discovery sees the momentum rows fetched during this refresh');
  assert.equal(t.results.length, 0);
  assert.equal(store.getState('momentum_last_rebalance_month'), null, 'rebalance not attempted before 16:10');
  env.clock = ny('2026-09-22T16:11');
  t = await harness.tick();
  const buy = t.results.find(r => r.side === 'buy');
  assert.equal(buy?.status, 'filled', JSON.stringify(t.results));
  assert.equal(buy.symbol, 'S00');
  assert.equal(store.getState('momentum_last_rebalance_month'), '2026-09');
  store.close();
}

// B. Restart at 16:21: refresh and rebalance in one tick; S00 only has an illiquid pool, S01's lookup is rate-limited
//    once, S02 stays rate-limited.
{
  const env = scenario({ start: ny('2026-09-22T16:21'), gecko: (i, n) => (i === 0 ? geckoPool(0, 3_000)
    : i === 1 ? (n === 1 ? tooMany() : geckoPool(1, 5_000_000)) : i === 2 ? tooMany() : ok({ data: [] })) });
  const store = openHarnessStore(':memory:');
  const logs = [];
  const harness = createHarness({ config, store, fetchImpl: env.fetchImpl, rpc: env.rpc, now: env.now, log: m => logs.push(m), paceMs: 0 });
  const t = await harness.tick();
  assert.deepEqual(store.getState('discovered_pools', []).map(p => p.symbol), ['S01'], 'illiquid S00 not registered; S01 found after one 429 retry');
  const tried = store.getState('discovery_tried', {});
  assert.equal(tried.S00?.result, 'illiquid'); assert.equal(tried.S01?.result, 'liquid');
  assert.equal(tried.S02, undefined, 'a lookup that stayed rate-limited is retried at the next refresh');
  assert.ok(logs.some(m => /below \$250000 reserve not registered: S00 \$3000/.test(m)), logs.join('\n'));
  const buy = t.results.find(r => r.side === 'buy');
  assert.equal(buy?.status, 'filled', `the newly discovered pool is priced in the same tick: ${JSON.stringify(t.results)}`);
  assert.equal(buy.symbol, 'S01');
  store.close();
}
console.log('harness-daily ok');
