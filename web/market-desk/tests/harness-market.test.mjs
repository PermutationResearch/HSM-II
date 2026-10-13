import assert from 'node:assert/strict';
import { etClock, session, poolReserves, simulateFill, maxBuyUsd, depthUsd, FILL_MODEL } from '../harness-market.mjs';
import { ny, poolState, NVDA, LOW_TOKEN } from './harness-fixtures.mjs';

// Clock and sessions in New York time (EDT in September; EST after the November switch).
assert.deepEqual(etClock(ny('2026-09-20T18:30')), { dow: 0, minutes: 18 * 60 + 30, date: '2026-09-20', month: '2026-09' });
assert.equal(etClock(Date.parse('2026-11-02T14:30:00Z') / 1000).minutes, 9 * 60 + 30, 'EST: 14:30 UTC is 09:30 in New York');
assert.equal(session(ny('2026-09-18T19:59')), 'post');
assert.equal(session(ny('2026-09-18T20:00')), 'weekend', 'primary market closes Friday 20:00');
assert.equal(session(ny('2026-09-20T19:59')), 'weekend');
assert.equal(session(ny('2026-09-20T20:00')), 'overnight', 'primary market reopens Sunday 20:00');
assert.equal(session(ny('2026-09-21T09:30')), 'regular');
assert.equal(session(ny('2026-09-21T05:00')), 'pre');

// Pool reserves recover the mid price in both token orientations.
for (const token of [NVDA, LOW_TOKEN]) {
  const s = poolState({ mid: 225, usdReserve: 2_000_000, token });
  const r = poolReserves({ sqrtPriceX96: s.sqrt_price_x96, liquidity: s.liquidity, token });
  assert.ok(Math.abs(r.mid / 225 - 1) < 1e-9, `mid recovered for ${token}`);
  assert.ok(Math.abs(r.usdReserve / 2_000_000 - 1) < 1e-6, 'virtual USD reserve recovered');
  assert.equal(r.tokenIsCurrency0, token === LOW_TOKEN);
}
assert.equal(poolReserves({ sqrtPriceX96: '0', liquidity: '1', token: NVDA }), null);

// Constant-product fills on virtual reserves: fee on input, impact vs mid, round trip loses fees + impact.
const r = { tokenReserve: 10_000, usdReserve: 2_000_000, mid: 200 };
const buy = simulateFill(r, { side: 'buy', usd: 20_000, feeBps: 30 });
const inAfterFee = 20_000 * 0.997, expectedOut = 10_000 * inAfterFee / (2_000_000 + inAfterFee);
assert.ok(Math.abs(buy.qty - expectedOut) < 1e-9); assert.equal(buy.fee_usd, 60); assert.equal(buy.model, FILL_MODEL);
// avg price = mid * (1 + in/U) / (1 - f): ~1% of the reserve plus the 0.30% fee.
assert.ok(Math.abs(buy.impact_bps - ((1 + inAfterFee / 2_000_000) / 0.997 - 1) * 10_000) < 1e-6, `impact = size share + fee (${buy.impact_bps})`);
const sell = simulateFill(r, { side: 'sell', qty: buy.qty, feeBps: 30 });
assert.ok(sell.usd < 20_000 && sell.impact_bps > 0, 'selling the same quantity back on the unchanged pool returns less than paid');
assert.throws(() => simulateFill(r, { side: 'buy', usd: 0, feeBps: 5 }), /positive/);
assert.throws(() => simulateFill(r, { side: 'hold', usd: 1, feeBps: 5 }), /unknown side/);

// maxBuyUsd is the largest buy within the impact cap; a fee above the cap leaves nothing.
const cap = maxBuyUsd(r, 5, 60);
assert.ok(simulateFill(r, { side: 'buy', usd: cap, feeBps: 5 }).impact_bps <= 60 + 1e-6);
assert.ok(simulateFill(r, { side: 'buy', usd: cap * 1.01, feeBps: 5 }).impact_bps > 60);
assert.ok(maxBuyUsd(r, 70, 60) < 1e-6, 'fee alone exceeds the impact cap');
assert.ok(Math.abs(depthUsd(r, 1) - 2_000_000 * (Math.sqrt(1.01) - 1)) < 1e-6);
console.log('harness-market ok');
