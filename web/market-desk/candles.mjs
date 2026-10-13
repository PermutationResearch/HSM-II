// OHLCV candles from observed swap fills. Pure: the caller supplies the fills
// (the in-memory stock-flow window or the accounting rows) and the clock.
//
// A candle's price is the observed trade price in USD per token, usd / amount.
// It is a DEX trade price, not a Robinhood quote, and per token rather than per
// share (a token can represent a multiple of a share). A fill without both a
// USD value and an amount has no price and is left out; an interval with no
// priced fill has no candle, never a zero or carried-forward one. `include`
// lets the caller drop fills whose USD value it does not trust (for example a
// swap priced through a thin memecoin pool); those are counted, not priced.
//
// A token often trades in several pools at very different prices (a main pool
// plus thin or abandoned ones). Mixing them draws wicks no one could trade, so a
// candle series comes from one pool: `pool` names it, 'all' mixes them, and by
// default the pool with the most USD volume in the window is used. Every pool
// seen is summarised so the caller can ask for another.

export const CANDLE_INTERVALS = Object.freeze({ '1m': 60, '5m': 300, '15m': 900, '1h': 3600 });

const finitePositive = (value) => typeof value === 'number' && Number.isFinite(value) && value > 0;

/**
 * @param {Iterable<{ts:number, token:string, usd:number|null, amount:number|null, side?:string}>} fills
 * @param {{ token: string, intervalSeconds: number, since: number, until: number }} options
 * @returns {{ candles: Array<{t:number, open:number, high:number, low:number, close:number,
 *   volume_usd:number, volume_tokens:number, trades:number, buys:number, sells:number}>,
 *   priced_fills:number, unpriced_fills:number, excluded_fills:number, first_ts:number|null, last_ts:number|null }}
 */
export function buildCandles(fills, { token, intervalSeconds, since, until, include = () => true, pool = null }) {
  if (!Number.isInteger(intervalSeconds) || intervalSeconds <= 0) throw new Error('intervalSeconds must be a positive integer');
  const wanted = String(token).toLowerCase();
  const priced = [];
  let unpriced = 0, excluded = 0;
  for (const fill of fills) {
    if (!fill || String(fill.token).toLowerCase() !== wanted) continue;
    if (!(fill.ts >= since && fill.ts <= until)) continue;
    if (!finitePositive(fill.usd) || !finitePositive(fill.amount)) { unpriced += 1; continue; }
    if (!include(fill)) { excluded += 1; continue; }
    priced.push(fill);
  }
  const pools = new Map();
  for (const fill of priced) {
    const key = fill.pool_id ?? null, entry = pools.get(key) ?? { pool_id: key, trades: 0, volume_usd: 0 };
    entry.trades += 1; entry.volume_usd += fill.usd;
    pools.set(key, entry);
  }
  const ranked = [...pools.values()].sort((a, b) => b.volume_usd - a.volume_usd || String(a.pool_id).localeCompare(String(b.pool_id)));
  const chosen = pool === 'all' ? 'all' : pool ?? ranked[0]?.pool_id ?? null;
  if (chosen !== 'all') {
    const kept = priced.filter((fill) => (fill.pool_id ?? null) === chosen);
    priced.length = 0; priced.push(...kept);
  }
  // Within one second, id order keeps open/close deterministic.
  priced.sort((a, b) => a.ts - b.ts || String(a.id ?? '').localeCompare(String(b.id ?? '')));
  const buckets = new Map();
  for (const fill of priced) {
    const t = Math.floor(fill.ts / intervalSeconds) * intervalSeconds;
    const price = fill.usd / fill.amount;
    const candle = buckets.get(t);
    if (!candle) {
      buckets.set(t, { t, open: price, high: price, low: price, close: price, volume_usd: fill.usd, volume_tokens: fill.amount,
        trades: 1, buys: fill.side === 'buy' ? 1 : 0, sells: fill.side === 'sell' ? 1 : 0 });
      continue;
    }
    candle.high = Math.max(candle.high, price);
    candle.low = Math.min(candle.low, price);
    candle.close = price;
    candle.volume_usd += fill.usd;
    candle.volume_tokens += fill.amount;
    candle.trades += 1;
    if (fill.side === 'buy') candle.buys += 1;
    if (fill.side === 'sell') candle.sells += 1;
  }
  return {
    candles: [...buckets.values()].sort((a, b) => a.t - b.t),
    priced_fills: priced.length,
    unpriced_fills: unpriced,
    excluded_fills: excluded,
    pool_id: chosen,
    pools: ranked,
    first_ts: priced[0]?.ts ?? null,
    last_ts: priced.at(-1)?.ts ?? null,
  };
}
