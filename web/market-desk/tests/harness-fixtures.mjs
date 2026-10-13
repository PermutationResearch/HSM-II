// Shared fixtures for harness tests: New York times (September 2026 = EDT, UTC-4) and pool states built from a mid price.
import { USDG } from '../harness-market.mjs';

export const NVDA = '0xd0601ce157db5bdc3162bbac2a2c8af5320d9eec'; // > USDG: token is currency1
export const LOW_TOKEN = '0x117cc2133c37b721f49de2a7a74833232b3b4c0c'; // SPY, < USDG: token is currency0

/** Unix seconds for a New York wall-clock time in September 2026 ('2026-09-20T18:30'). */
export const ny = local => Date.parse(`${local}:00Z`) / 1000 + 4 * 3600;

/** sqrtPriceX96 and liquidity for a token/USDG pool with the given mid (USD per token) and virtual USD reserve. */
export function poolState({ mid, usdReserve, token = NVDA }) {
  const tokenIsCurrency0 = BigInt(token) < BigInt(USDG);
  const raw = tokenIsCurrency0 ? mid * 1e6 / 1e18 : 1e18 / (mid * 1e6); // currency1 raw per currency0 raw
  const sqrtReal = Math.sqrt(raw);
  const sqrtPriceX96 = BigInt(Math.round(sqrtReal * 2 ** 48)) * (1n << 48n);
  const usdRaw = usdReserve * 1e6;
  const L = tokenIsCurrency0 ? usdRaw / sqrtReal : usdRaw * sqrtReal; // y = L*sqrt (currency1), x = L/sqrt (currency0)
  return { sqrt_price_x96: sqrtPriceX96.toString(), liquidity: BigInt(Math.round(L)).toString() };
}

export function poolObs({ key = 'NVDA', token = NVDA, mid, usdReserve = 2_000_000, at, fetchedAt = at, feeBps = 5, venue = 'v3', oraclePaused = false }) {
  return { source: 'test/pool', kind: 'pool', key, observed_at: at, fetched_at: fetchedAt, max_age_s: 120,
    value: { pool: '0xpool', venue, token, ...poolState({ mid, usdReserve, token }), fee_bps: feeBps, fee_source: 'onchain:fee()', mid,
      token_reserve: usdReserve / mid, usd_reserve: usdReserve, oracle_paused: oraclePaused, block_number: 1 } };
}

export function quoteObs({ key = 'NVDA', token = NVDA, mid, at, fetchedAt = at, halted = false, pending = null, status = 'available' }) {
  return { source: 'test/quote', kind: 'quote', key, observed_at: at, fetched_at: fetchedAt, max_age_s: 120,
    value: { token, status, halted, bid: mid * 0.9999, ask: mid * 1.0001, mid, underlying_mid: mid, multiplier: 1,
      conversion_status: 'available', pending_multiplier: pending, asset_status: 'ASSET_STATUS_ACTIVE' } };
}

export function futuresObs({ key = 'NQ=F', close, at, fetchedAt = at }) {
  return { source: 'test/futures', kind: 'futures', key, observed_at: at, fetched_at: fetchedAt, max_age_s: 1800, value: { close, bar_start: at - 900 } };
}
