import { officialEntries } from './official-fixture.mjs';
import assert from "node:assert/strict";
import { composeStockBuyers, composeStocks } from "../stocks.mjs";

const real = "0x" + "1".repeat(40), fake = "0x" + "2".repeat(40), discovered = "0x" + "3".repeat(40);
const options = {
  // Multiplier 1: one token is one share, so the per-share oracle needs no conversion here (see stocks-oracle-unit.test.mjs for others).
  authenticatedIssuers: officialEntries([{address:real,symbol:'IBM'}, {address:discovered,symbol:'QQQ'}],100).map(entry => ({...entry, current_multiplier: '1'})),
  issuers: [{ address: real, symbol: "IBM", proved_at: 10 }],
  metadata: new Map([[fake, { symbol: "IBM", issuer: true, resolved: true }], [discovered, { symbol: "QQQ", resolved: true }]]),
  equity: new Map([[real, { equity: true, oracle_paused: false }], [fake, { equity: false }], [discovered, { equity: true, oracle_paused: false }]]),
  observations: [{ token: real, mark: 110, usd_in: 100, usd_out: 20, net_usd: 80, trades: 3, buyers: 2, last_ts: 99 }],
  oracleFor: () => ({ usd_approx: 100, updated_at: 95, stale: false }), now: 100,
};
const report = composeStocks(options);
assert.deepEqual(report.rows.map((row) => row.token), [real, discovered], "a copied ticker and issuer name do not admit an impostor");
assert.equal(report.rows[0].observed_volume_usd, 120);
assert.ok(Math.abs(report.rows[0].trade_vs_oracle_pct - 10) < 1e-10);
assert.equal(report.rows[1].trade_price_usd, null, "an oracle is never substituted for an unobserved trade price");
assert.equal(report.rows[1].observed_volume_usd, null);
assert.equal(report.coverage.observed_contracts, 1);
const stale = composeStocks({ ...options, oracleFor: () => ({ usd_approx: 100, updated_at: 1, stale: true }) });
assert.equal(stale.rows[0].oracle_stale, true);
assert.equal(stale.rows[0].trade_vs_oracle_pct, null, "stale references cannot produce a current divergence");
const paused = composeStocks({ ...options, equity: new Map([[real, { equity: true, oracle_paused: true }]]) });
assert.equal(paused.rows[0].oracle_usd, null, "a paused token cannot use its reference feed");
const unpriced = composeStocks({ ...options, observations: [{ ...options.observations[0], usd_in: null, net_usd: null }] });
assert.equal(unpriced.rows[0].observed_volume_usd, null, "incomplete economics remain null");
assert.deepEqual(composeStocks().rows, [], "no evidence gives an empty universe, not fixture stocks");
const quoted = composeStocks({ ...options, quoteMomentumFor: (token) => token === real ? { quote_status: "ready", quote_move_5m_pct: 0.5, quote_volatility_1m_pct: 0.2, quote_points: 40 } : null, activityEventsFor: (token) => token === real ? 7 : -1 });
assert.equal(quoted.rows[0].quote_move_5m_pct, 0.5, "quote momentum reaches the verified row"); assert.equal(quoted.rows[0].activity_events_1h, 7);
assert.equal(quoted.rows[1].quote_status, "unavailable", "rows without quote history carry explicit unavailable fields"); assert.equal(quoted.rows[1].quote_move_5m_pct, null); assert.equal(quoted.rows[1].activity_events_1h, null, "invalid counts are dropped");
assert.equal(quoted.rows[0].momentum_5m_pct, null, "quote moves never overwrite trade momentum fields");
console.log("stocks: identity admission, missing economics, independent prices, stale and paused references passed");

const intraday = composeStocks({ ...options, intradayFor: (token) => ({ momentum_5m_pct: token === real ? 2.5 : null, intraday_status: 'ready' }) });
assert.equal(intraday.rows[0].momentum_5m_pct, 2.5, 'intraday signal joins by contract identity');
assert.equal(intraday.rows[1].momentum_5m_pct, null);
assert.equal(report.rows[0].volatility_1m_pct, null, 'missing intraday evidence remains unknown');

const wallet = "0x" + "a".repeat(40);
const second = "0x" + "b".repeat(40);
const stockBuys = composeStockBuyers({
  isVerifiedStock: (token) => [real, discovered].includes(token), observedSince: 10,
  fills: [
    { id: "one", tx: "0x1", token: real, wallet, symbol: "IBM", side: "buy", usd: 50, ts: 20, origin: "live-rpc", pool_verified: true, wallet_settlement_verified: true, wallet_source: "tx-sender", canonicality: "safe" },
    { id: "two", tx: "0x2", token: discovered, wallet, symbol: "QQQ", side: "buy", usd: 80, ts: 30, origin: "live-rpc", pool_verified: true, wallet_settlement_verified: true, wallet_source: "tx-sender", canonicality: "finalized" },
    { id: "three", tx: "0x3", token: real, wallet: second, symbol: "IBM", side: "buy", usd: 20, ts: 40, origin: "live-rpc", pool_verified: true, wallet_settlement_verified: true, wallet_source: "tx-sender", canonicality: "finalized" },
    { id: "four", tx: "0x4", token: real, wallet, symbol: "IBM", side: "buy", usd: 10, ts: 50, origin: "live-rpc", pool_verified: false, wallet_settlement_verified: true, wallet_source: "tx-sender", canonicality: "finalized" },
    { id: "five", tx: "0x5", token: fake, wallet, symbol: "IBM", side: "buy", usd: 10, ts: 50, origin: "live-rpc", pool_verified: true, wallet_settlement_verified: true, wallet_source: "tx-sender", canonicality: "finalized" },
  ],
});
assert.equal(stockBuys.rows.length, 1, "one-off, unverified-pool, and copied-symbol purchases cannot create a repeat buyer");
assert.equal(stockBuys.rows[0].wallet, wallet);
assert.equal(stockBuys.rows[0].stock_buy_transactions, 2);
assert.equal(stockBuys.rows[0].distinct_stocks, 2);
assert.equal(stockBuys.rows[0].observed_spend_usd, 130);
const unpricedBuyer = composeStockBuyers({ isVerifiedStock: () => true, fills: [
  { id: "one", tx: "0x1", token: real, wallet, side: "buy", usd: null, ts: 20, origin: "live-rpc", pool_verified: true, wallet_settlement_verified: true, wallet_source: "tx-sender", canonicality: "safe" },
  { id: "two", tx: "0x2", token: real, wallet, side: "buy", usd: 80, ts: 30, origin: "live-rpc", pool_verified: true, wallet_settlement_verified: true, wallet_source: "tx-sender", canonicality: "safe" },
] });
assert.equal(unpricedBuyer.rows[0].observed_spend_usd, null, "an unpriced purchase must not become a partial total");
console.log("stocks: repeat buyer admission and unknown spend passed");
