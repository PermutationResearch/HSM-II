import assert from 'node:assert/strict';
import { evaluateOrder } from '../harness-risk.mjs';
import { DEFAULT_HARNESS_CONFIG as config } from '../harness-config.mjs';
import { ny, poolObs } from './harness-fixtures.mjs';

const at = ny('2026-09-22T11:00'), L = config.limits;
const pool = (over = {}) => ({ ...poolObs({ mid: 200, at, ...over }), fresh: true });
const book = (over = {}) => ({ cash: 100_000, equity: 100_000, peak_equity: 100_000, day_start_equity: 100_000, gross_value: 0, positions: new Map(), ...over });
const buy = (over = {}) => ({ signal: 'momentum_6_1', symbol: 'NVDA', side: 'buy', target_pct: 5, ...over });

let r = evaluateOrder({ proposal: buy(), portfolio: book(), pool: pool(), limits: L, at });
assert.equal(r.status, 'approved'); assert.equal(Math.round(r.usd), 5000); assert.match(r.reasons[0], /signal target/);

r = evaluateOrder({ proposal: buy({ target_pct: 20 }), portfolio: book(), pool: pool(), limits: L, at });
assert.equal(r.usd, L.max_order_usd, 'the per-order cap binds before the 20% position cap'); assert.match(r.reasons[0], /max order/);

// Thin pool: 0.30% fee + 60 bps impact cap leaves ~30 bps of a $200k virtual reserve (~$600).
r = evaluateOrder({ proposal: buy(), portfolio: book(), pool: pool({ usdReserve: 200_000, feeBps: 30 }), limits: L, at });
assert.equal(r.status, 'approved'); assert.match(r.reasons[0], /pool impact/); assert.ok(r.usd > 550 && r.usd < 650, `${r.usd}`);
assert.ok(r.preview.impact_bps <= L.max_impact_bps + 1e-6);
r = evaluateOrder({ proposal: buy(), portfolio: book(), pool: pool({ usdReserve: 50_000, feeBps: 30 }), limits: L, at });
assert.equal(r.status, 'rejected'); assert.match(r.reasons[0], /minimum/);

// Kill switches block entries.
assert.match(evaluateOrder({ proposal: buy(), portfolio: book({ equity: 84_000 }), pool: pool(), limits: L, at }).reasons[0], /drawdown kill switch/);
assert.match(evaluateOrder({ proposal: buy(), portfolio: book({ equity: 95_500 }), pool: pool(), limits: L, at }).reasons[0], /daily loss limit/);

// Session switches block entries, except the weekend reopen rule that is designed to act before 20:00.
assert.match(evaluateOrder({ proposal: buy(), portfolio: book(), pool: pool(), limits: L, at: ny('2026-09-22T15:59') }).reasons[0], /session switch/);
assert.equal(evaluateOrder({ proposal: buy({ weekend: true }), portfolio: book(), pool: pool(), limits: L, at: ny('2026-09-20T19:59') }).status, 'approved');

// Gross exposure and cash.
r = evaluateOrder({ proposal: buy({ target_pct: 20 }), portfolio: book({ gross_value: 78_000, cash: 22_000 }), pool: pool(), limits: L, at });
assert.equal(Math.round(r.usd), 2000, 'only 2% of gross capacity left');

// Existing position, sells, stale pool, assumed fee.
const held = new Map([['NVDA', { qty: 10, value: 2000, signal: 'momentum_6_1' }]]);
assert.match(evaluateOrder({ proposal: buy(), portfolio: book({ positions: held }), pool: pool(), limits: L, at }).reasons[0], /already held/);
r = evaluateOrder({ proposal: { signal: 'after_hours_drop_exit', symbol: 'NVDA', side: 'sell' }, portfolio: book({ positions: held, equity: 50_000 }), pool: pool(), limits: L, at });
assert.equal(r.status, 'approved', 'exits are allowed even with the kill switch tripped'); assert.equal(r.qty, 10);
assert.equal(evaluateOrder({ proposal: { symbol: 'NVDA', side: 'sell' }, portfolio: book(), pool: pool(), limits: L, at }).status, 'rejected');
assert.match(evaluateOrder({ proposal: buy(), portfolio: book(), pool: { ...pool(), fresh: false }, limits: L, at }).reasons[0], /no fresh pool state/);
const assumed = pool(); assumed.value.fee_source = 'assumed:hook-fee (slot0.lpFee = 0)';
assert.ok(evaluateOrder({ proposal: buy(), portfolio: book(), pool: assumed, limits: L, at }).reasons.some(x => /assumption/.test(x)));
console.log('harness-risk ok');
