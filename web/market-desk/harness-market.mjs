// Pure market helpers for the paper-trading harness: New York session clock and Uniswap pool fill estimates.
// Fill model: the pool's current in-range liquidity L at sqrtPriceX96 behaves like constant-product virtual
// reserves (x = L/sqrtP, y = L*sqrtP). This is exact only while the swap stays inside the current tick range; tick
// crossings are ignored, so every simulated fill carries FILL_MODEL and the risk engine caps price impact.
export const FILL_MODEL = 'single-range-constant-L/v1';
export const USDG = '0x5fc5360d0400a0fd4f2af552add042d716f1d168';
const Q96 = 1n << 96n;
const DAYS = ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat'];
const etFormat = new Intl.DateTimeFormat('en-US', { timeZone: 'America/New_York', hourCycle: 'h23', weekday: 'short',
  year: 'numeric', month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit' });

/** New York wall clock for a Unix time: day of week (0 = Sunday), minutes after midnight, date and month keys. */
export function etClock(ts) {
  const p = Object.fromEntries(etFormat.formatToParts(new Date(ts * 1000)).map(x => [x.type, x.value]));
  return { dow: DAYS.indexOf(p.weekday), minutes: Number(p.hour) * 60 + Number(p.minute),
    date: `${p.year}-${p.month}-${p.day}`, month: `${p.year}-${p.month}` };
}

/** Robinhood Stock Token sessions: weekend = primary market closed (Fri 20:00 to Sun 20:00 ET). */
export function session(ts) {
  const { dow, minutes } = etClock(ts);
  if ((dow === 5 && minutes >= 1200) || dow === 6 || (dow === 0 && minutes < 1200)) return 'weekend';
  if (minutes >= 570 && minutes < 960) return 'regular';
  if (minutes >= 960 && minutes < 1200) return 'post';
  if (minutes >= 240 && minutes < 570) return 'pre';
  return 'overnight';
}

/** Virtual reserves in human units for a stock-token/USDG pool (token 18 dp, USDG 6 dp). */
export function poolReserves({ sqrtPriceX96, liquidity, token, tokenDecimals = 18, usdDecimals = 6 }) {
  const sqrt = BigInt(sqrtPriceX96), L = BigInt(liquidity);
  if (sqrt <= 0n || L <= 0n) return null;
  const x = Number((L * Q96) / sqrt), y = Number((L * sqrt) / Q96); // raw currency0 / currency1 virtual reserves
  const tokenIsCurrency0 = BigInt(token) < BigInt(USDG);
  const tokenReserve = (tokenIsCurrency0 ? x : y) / 10 ** tokenDecimals;
  const usdReserve = (tokenIsCurrency0 ? y : x) / 10 ** usdDecimals;
  if (!(tokenReserve > 0) || !(usdReserve > 0)) return null;
  return { tokenReserve, usdReserve, mid: usdReserve / tokenReserve, tokenIsCurrency0 };
}

/** USD that moves the pool price by `pct` percent (either direction, fee excluded), single-range estimate. */
export function depthUsd(reserves, pct) {
  return reserves.usdReserve * (Math.sqrt(1 + pct / 100) - 1);
}

/** Simulated swap. side 'buy' spends `usd` for tokens; side 'sell' sells `qty` tokens for USD. Fee in bps of input. */
export function simulateFill(reserves, { side, usd, qty, feeBps }) {
  const f = feeBps / 10_000;
  if (!(f >= 0 && f < 1)) throw new RangeError('fee must be in [0, 10000) bps');
  const { tokenReserve: T, usdReserve: U, mid } = reserves;
  if (side === 'buy') {
    if (!(usd > 0)) throw new RangeError('buy needs a positive USD amount');
    const inAfterFee = usd * (1 - f), out = T * inAfterFee / (U + inAfterFee), price = usd / out;
    return { side, qty: out, usd, avg_price: price, mid_before: mid, fee_usd: usd * f,
      impact_bps: (price / mid - 1) * 10_000, mid_after: (U + inAfterFee) / (T - out), model: FILL_MODEL };
  }
  if (side === 'sell') {
    if (!(qty > 0)) throw new RangeError('sell needs a positive token quantity');
    const inAfterFee = qty * (1 - f), out = U * inAfterFee / (T + inAfterFee), price = out / qty;
    return { side, qty, usd: out, avg_price: price, mid_before: mid, fee_usd: qty * f * mid,
      impact_bps: (1 - price / mid) * 10_000, mid_after: (U - out) / (T + inAfterFee), model: FILL_MODEL };
  }
  throw new RangeError(`unknown side ${side}`);
}

/** Largest buy (USD) whose all-in cost stays within maxImpactBps of mid, fee included. */
export function maxBuyUsd(reserves, feeBps, maxImpactBps) {
  let lo = 0, hi = reserves.usdReserve;
  for (let i = 0; i < 60; i++) {
    const mid = (lo + hi) / 2;
    if (mid > 0 && simulateFill(reserves, { side: 'buy', usd: mid, feeBps }).impact_bps <= maxImpactBps) lo = mid; else hi = mid;
  }
  return lo;
}
