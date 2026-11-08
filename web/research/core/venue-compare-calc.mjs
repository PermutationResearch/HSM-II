// Trusted, versioned calculation for the venue comparison. Pure: same snapshots, same bytes out.
// Any change to the output for the same input must bump CALC_VERSION, because
// saved runs recompute with the version that produced them.
import { add, sub, mul, div, round, compare, isDecimal } from './decimal.mjs';

export const CALC_ID = 'venue-compare';
export const CALC_VERSION = '2';
export const MAX_OBSERVATION_SKEW_MS = 5000;

const bestOf = (levels, direction) => levels.reduce((best, [price]) => (best === null || compare(price, best) * direction > 0 ? price : best), null);

function backpackFigures(fields) {
  const reasons = [];
  if (!fields) return { reasons: ['Backpack book unavailable'] };
  const usable = side => (Array.isArray(side) ? side : []).filter(level => Array.isArray(level) && isDecimal(level[0]) && isDecimal(level[1]) && compare(level[0], '0') > 0 && compare(level[1], '0') > 0);
  const best_bid = bestOf(usable(fields.bids), 1), best_ask = bestOf(usable(fields.asks), -1);
  if (best_bid === null || best_ask === null) return { reasons: ['Backpack book has no usable bid or ask'] };
  if (compare(best_bid, best_ask) >= 0) return { best_bid, best_ask, reasons: ['Backpack book is crossed or locked'] };
  const mid = div(add(best_bid, best_ask), '2', 8);
  return { best_bid, best_ask, mid, spread_bps: div(mul(sub(best_ask, best_bid), '10000'), mid, 4), reasons };
}

function hyperliquidFigures(fields) {
  if (!fields) return { reasons: ['Hyperliquid context unavailable'] };
  if (!isDecimal(fields.midPx) || compare(fields.midPx, '0') <= 0) return { reasons: ['Hyperliquid reported no mid price for this market'] };
  return { mid: round(fields.midPx, 8), reasons: [] };
}

function polymarketFigures(fields) {
  if (!fields) return { markets: [], reasons: ['Polymarket search unavailable'] };
  const markets = (Array.isArray(fields.markets) ? fields.markets : []).map(market => ({
    question: market.question,
    outcomes: (Array.isArray(market.outcomes) ? market.outcomes : [])
      .filter(outcome => isDecimal(outcome.price) && compare(outcome.price, '0') >= 0 && compare(outcome.price, '1') <= 0)
      .map(outcome => ({ label: outcome.label, price: outcome.price })),
  }));
  return { markets, reasons: markets.length ? [] : ['Polymarket returned no matching open market'] };
}

// Version 1, kept so receipts it produced keep reproducing. Do not change.
export function calculateVenueCompareV1({ backpack, hyperliquid, polymarket }) {
  const book = backpackFigures(backpack?.fields ?? null);
  const perp = hyperliquidFigures(hyperliquid?.fields ?? null);
  const market = polymarketFigures(polymarket?.fields ?? null);
  const skew = backpack && hyperliquid ? Math.abs(backpack.observed_at_ms - hyperliquid.observed_at_ms) : null;
  const reasons = [...book.reasons, ...perp.reasons, ...market.reasons];
  let basis_usd = null, basis_bps = null;
  if (book.mid && perp.mid) {
    if (skew > MAX_OBSERVATION_SKEW_MS) reasons.push(`Observations are ${skew} ms apart, over the ${MAX_OBSERVATION_SKEW_MS} ms limit`);
    else {
      basis_usd = sub(book.mid, perp.mid);
      basis_bps = div(mul(basis_usd, '10000'), perp.mid, 4);
    }
  }
  return {
    calc_id: CALC_ID,
    calc_version: '1',
    backpack: { best_bid: book.best_bid ?? null, best_ask: book.best_ask ?? null, mid: book.mid ?? null, spread_bps: book.spread_bps ?? null },
    hyperliquid: { mid: perp.mid ?? null },
    basis: { backpack_minus_hyperliquid: basis_usd, bps_of_hyperliquid: basis_bps, observation_skew_ms: skew, comparable: basis_bps !== null },
    polymarket: { markets: market.markets },
    reasons,
  };
}

// ---------------------------------------------------------------------------
// Version 2 (2026-11-07, after an independent review). Differences from v1:
// - A book level that does not parse refuses the book instead of being skipped,
//   so a malformed best level can no longer leave a worse level looking best.
// - Backpack's own timestamp is checked: a book older than the limit refuses
//   the comparison, and its age is in the output.
// - Prices that round to zero give a reason instead of a division error.
// - Polymarket markets with a missing or invalid outcome price are dropped with
//   a reason rather than shrinking silently.
// - Large venue gaps, wide spreads and a Hyperliquid mid far from its mark are
//   flagged. Flags are policy checks, not market facts; the numbers stay shown.

export const POLICY = Object.freeze({
  max_book_age_ms: 10_000,
  max_future_ms: 2_000,
  max_observation_skew_ms: MAX_OBSERVATION_SKEW_MS,
  flag_basis_bps: '100',
  flag_spread_bps: '50',
  flag_mid_mark_bps: '50',
});

const abs = value => (compare(value, '0') < 0 ? sub('0', value) : value);
const bpsOf = (part, whole) => div(mul(part, '10000'), whole, 4);

/** Backpack's book time in ms: v2 snapshots say microseconds; older ones are inferred by size. */
export function providerTimeMs(providerTime) {
  const value = providerTime?.timestamp;
  if (typeof value !== 'number' || !Number.isFinite(value) || value <= 0) return null;
  if (providerTime.unit === 'microseconds' || value > 1e14) return Math.floor(value / 1000);
  if (providerTime.unit === 'milliseconds' || value > 1e11) return Math.floor(value);
  return null;
}

function backpackFiguresV2(snapshot) {
  const fields = snapshot?.fields ?? null;
  if (!fields) return { reasons: ['Backpack book unavailable'], flags: [], age_ms: null };
  const sides = [fields.bids, fields.asks].map(side => (Array.isArray(side) ? side : []));
  const unparseable = sides.flat().filter(level => !(Array.isArray(level) && isDecimal(level[0]) && isDecimal(level[1]))).length;
  const timeMs = providerTimeMs(snapshot.provider_time);
  const age_ms = timeMs === null ? null : snapshot.observed_at_ms - timeMs;
  const flags = [];
  if (age_ms === null) flags.push('Backpack gave no usable book time; the book\'s age is unknown');
  if (unparseable) return { reasons: [`Backpack book has ${unparseable} level(s) that do not parse; refusing the book`], flags, age_ms };
  if (age_ms !== null && age_ms > POLICY.max_book_age_ms) return { reasons: [`Backpack book is ${Math.round(age_ms / 1000)} s old, over the ${POLICY.max_book_age_ms / 1000} s limit`], flags, age_ms };
  if (age_ms !== null && age_ms < -POLICY.max_future_ms) return { reasons: [`Backpack book time is ${Math.round(-age_ms / 1000)} s ahead of its receipt`], flags, age_ms };
  const usable = side => side.filter(([price, size]) => compare(price, '0') > 0 && compare(size, '0') > 0);
  const best_bid = bestOf(usable(sides[0]), 1), best_ask = bestOf(usable(sides[1]), -1);
  if (best_bid === null || best_ask === null) return { reasons: ['Backpack book has no usable bid or ask'], flags, age_ms };
  if (compare(best_bid, best_ask) >= 0) return { best_bid, best_ask, reasons: ['Backpack book is crossed or locked'], flags, age_ms };
  const mid = div(add(best_bid, best_ask), '2', 8);
  if (compare(mid, '0') <= 0) return { best_bid, best_ask, reasons: ['Backpack midpoint rounds to zero at 8 decimals'], flags, age_ms };
  const spread_bps = bpsOf(sub(best_ask, best_bid), mid);
  if (compare(spread_bps, POLICY.flag_spread_bps) > 0) flags.push(`Backpack spread is ${spread_bps} bps, over the ${POLICY.flag_spread_bps} bps check`);
  return { best_bid, best_ask, mid, spread_bps, reasons: [], flags, age_ms };
}

function hyperliquidFiguresV2(fields) {
  if (!fields) return { reasons: ['Hyperliquid context unavailable'], flags: [] };
  if (!isDecimal(fields.midPx) || compare(fields.midPx, '0') <= 0) return { reasons: ['Hyperliquid reported no mid price for this market'], flags: [] };
  const mid = round(fields.midPx, 8);
  if (compare(mid, '0') <= 0) return { reasons: ['Hyperliquid mid rounds to zero at 8 decimals'], flags: [] };
  const flags = [];
  if (isDecimal(fields.markPx) && compare(fields.markPx, '0') > 0) {
    const gap = bpsOf(abs(sub(mid, fields.markPx)), fields.markPx);
    if (compare(gap, POLICY.flag_mid_mark_bps) > 0) flags.push(`Hyperliquid mid is ${gap} bps from its mark price, over the ${POLICY.flag_mid_mark_bps} bps check`);
  }
  return { mid, reasons: [], flags };
}

function polymarketFiguresV2(fields) {
  if (!fields) return { markets: [], reasons: ['Polymarket search unavailable'] };
  const reasons = [], markets = [];
  for (const market of Array.isArray(fields.markets) ? fields.markets : []) {
    const outcomes = Array.isArray(market.outcomes) ? market.outcomes : [];
    const valid = outcomes.length > 0 && outcomes.every(o => typeof o?.label === 'string' && isDecimal(o.price) && compare(o.price, '0') >= 0 && compare(o.price, '1') <= 0);
    if (!valid) { reasons.push(`Polymarket market dropped: missing or invalid outcome prices (${String(market.question ?? 'unnamed').slice(0, 80)})`); continue; }
    markets.push({ question: market.question, outcomes: outcomes.map(o => ({ label: o.label, price: o.price })) });
  }
  if (!markets.length) reasons.push('Polymarket returned no matching open market');
  return { markets, reasons };
}

export function calculateVenueCompare({ backpack, hyperliquid, polymarket }) {
  const book = backpackFiguresV2(backpack ?? null);
  const perp = hyperliquidFiguresV2(hyperliquid?.fields ?? null);
  const market = polymarketFiguresV2(polymarket?.fields ?? null);
  const skew = backpack && hyperliquid ? Math.abs(backpack.observed_at_ms - hyperliquid.observed_at_ms) : null;
  const reasons = [...book.reasons, ...perp.reasons, ...market.reasons];
  const flags = [...book.flags, ...perp.flags];
  let basis_usd = null, basis_bps = null;
  if (book.mid && perp.mid) {
    if (skew > POLICY.max_observation_skew_ms) reasons.push(`Observations are ${skew} ms apart, over the ${POLICY.max_observation_skew_ms} ms limit`);
    else {
      basis_usd = sub(book.mid, perp.mid);
      basis_bps = bpsOf(basis_usd, perp.mid);
      if (compare(abs(basis_bps), POLICY.flag_basis_bps) > 0) flags.push(`Venues differ by ${basis_bps} bps, over the ${POLICY.flag_basis_bps} bps check; verify before relying on it`);
    }
  }
  return {
    calc_id: CALC_ID,
    calc_version: CALC_VERSION,
    backpack: { best_bid: book.best_bid ?? null, best_ask: book.best_ask ?? null, mid: book.mid ?? null, spread_bps: book.spread_bps ?? null, book_age_ms: book.age_ms ?? null },
    hyperliquid: { mid: perp.mid ?? null },
    basis: { backpack_minus_hyperliquid: basis_usd, bps_of_hyperliquid: basis_bps, observation_skew_ms: skew, comparable: basis_bps !== null },
    polymarket: { markets: market.markets },
    reasons,
    flags,
    policy: POLICY,
  };
}
