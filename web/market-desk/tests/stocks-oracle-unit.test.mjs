import assert from 'node:assert/strict';
import { composeStocks } from '../stocks.mjs';
import { officialEntries } from './official-fixture.mjs';
// The Chainlink equity feed prices ONE SHARE. A token is `current_multiplier` shares, so the oracle must be converted
// with the official catalog multiplier before it is compared with (or shown next to) a per-token trade price.
const token = '0x' + '1'.repeat(40), now = Math.floor(Date.now() / 1000);
const entries = (over = {}) => officialEntries([{ address: token, symbol: 'CRWD' }], now).map(entry => ({ ...entry, ...over }));
const compose = (issuerOver, extra = {}) => composeStocks({
  authenticatedIssuers: entries(issuerOver), equity: new Map([[token, { equity: true, oracle_paused: false }]]),
  oracleFor: () => ({ usd_approx: 100, updated_at: now - 30, stale: false }),
  observations: [{ token, mark: 400, usd_in: 800, usd_out: 0, net_usd: 800, trades: 2, buyers: 1, last_ts: now - 10 }], now, ...extra }).rows[0];

const four = compose({ current_multiplier: '4.000000000000000000' });
assert.equal(four.oracle_usd, 400, 'a $100/share oracle is $400 per token at multiplier 4');
assert.equal(four.oracle_unit, 'token'); assert.equal(four.oracle_share_usd, 100); assert.equal(four.oracle_multiplier, 4);
assert.ok(Math.abs(four.trade_vs_oracle_pct) < 1e-9, `a $400 per-token trade against a $400 per-token oracle is flat, got ${four.trade_vs_oracle_pct}`);
assert.equal(four.display_price_kind, 'oracle', 'a fresh reference still outranks an observed trade'); assert.equal(four.display_price_usd, 400); assert.equal(four.display_price_unit, 'token');

const off = compose({ current_multiplier: '4.000000000000000000' }, { observations: [{ token, mark: 440, usd_in: 1, usd_out: 0, net_usd: 1, trades: 1, buyers: 1, last_ts: now - 10 }] });
assert.ok(Math.abs(off.trade_vs_oracle_pct - 10) < 1e-9, 'divergence is measured per token');

for (const [name, over] of [
  ['multiplier absent from the catalog', {}],
  ['effective corporate action pending', { current_multiplier: '4', pending_multiplier: '8', pending_multiplier_effective_time: new Date((now - 5) * 1000).toISOString() }],
  ['catalog metadata older than the conversion window', { current_multiplier: '4', fetched_at: now - 1000 }],
]) {
  const row = compose(over);
  assert.equal(row.oracle_unit, 'share', `${name}: oracle stays per share`); assert.equal(row.oracle_usd, 100);
  assert.equal(row.trade_vs_oracle_pct, null, `${name}: no per-token vs per-share divergence`);
  assert.equal(row.display_price_unit, 'share', `${name}: the displayed reference is marked per share`); assert.equal(row.display_price_kind, 'oracle');
  assert.notEqual(row.oracle_conversion_status, 'available');
}
// a not-yet-effective pending action does not block the current multiplier; metadata 10 minutes old still converts
const later = compose({ current_multiplier: '4', pending_multiplier: '8', pending_multiplier_effective_time: new Date((now + 3600) * 1000).toISOString(), fetched_at: now - 600 });
assert.equal(later.oracle_unit, 'token'); assert.equal(later.oracle_usd, 400);
// a per-token quote outranks everything; a per-share quote is labelled per share and reports why
const quoted = compose({ current_multiplier: '4' }, { quoteFor: () => ({ status: 'available', token_mid_usd: 401, underlying_mid_usd: 100.25, generated_at: now, token_conversion_status: 'available' }) });
assert.equal(quoted.display_price_kind, 'token_quote'); assert.equal(quoted.display_price_unit, 'token');
const shareOnly = compose({}, { oracleFor: () => null, quoteFor: () => ({ status: 'available', token_mid_usd: null, underlying_mid_usd: 100.25, generated_at: now, token_conversion_status: 'multiplier_unavailable' }) });
assert.equal(shareOnly.display_price_kind, 'share_quote'); assert.equal(shareOnly.display_price_unit, 'share'); assert.equal(shareOnly.token_conversion_status, 'multiplier_unavailable');
// a convertible oracle outranks a per-share quote when no per-token quote exists
const tokenOracleBeatsShareQuote = compose({ current_multiplier: '4' }, { quoteFor: () => ({ status: 'available', token_mid_usd: null, underlying_mid_usd: 100.25, generated_at: now, token_conversion_status: 'catalog_stale' }) });
assert.equal(tokenOracleBeatsShareQuote.display_price_kind, 'oracle'); assert.equal(tokenOracleBeatsShareQuote.display_price_unit, 'token');
console.log('stocks oracle unit: per-share oracle converted with the official multiplier, gated and labelled per share otherwise passed');
