import assert from "node:assert/strict";
import { createLiveAnalytics } from "../live-analytics.mjs";

function fill(overrides = {}) {
  return { token: "token", symbol: "TOK", name: "Token", wallet: "alice", handle: "alice", side: "buy", ts: 100, amount: 1, usd: 10, price: 10, ...overrides };
}

{
  const analytics = createLiveAnalytics();
  analytics.record(fill());
  analytics.record(fill({ side: "sell", ts: 110 }));
  analytics.record(fill({ wallet: "bob", handle: "bob", ts: 120 }));
  assert.equal(analytics.tokensView()[0].traders, 2, "a wallet trading both sides counts once");
}

{
  const analytics = createLiveAnalytics({ markFor: () => 20 });
  analytics.record(fill({ ts: 300, price: 10 }));
  analytics.record(fill({ wallet: "bob", handle: "bob", ts: 200, price: 5 }));
  analytics.record(fill({ ts: 100, price: 4, usd: 4 }));
  const token = analytics.tokensView()[0];
  const flow = analytics.flowView()[0];
  assert.equal(token.first_buyer.ts, 100, "backfilled buy replaces the wallet's later first buy");
  assert.equal(flow.lead.ts, token.first_buyer.ts, "flow and token views use the same earliest buy");
  assert.equal(flow.followers[0].lag_seconds, 100);
  assert.equal(token.since_first_buy_pct, 400, "performance uses the earliest buy price");
}

{
  const analytics = createLiveAnalytics();
  analytics.record(fill({ usd: null, price: null }));
  analytics.record(fill({ wallet: "bob", handle: "bob", ts: 110 }));
  const token = analytics.tokensView()[0];
  assert.equal(token.usd_in, null, "a partly unpriced buy total is unknown");
  assert.equal(token.usd_out, 0, "an observed window with no sells has zero sell volume");
  assert.equal(token.net_usd, null, "unknown input does not produce a numeric net");
  assert.equal(token.first_buyer.usd, null, "unknown first-buy size is not zero");
  assert.equal(analytics.flowView()[0].total_usd, null);
  assert.equal(analytics.radarView()[0].usd_in, null);
  analytics.record(fill({ side: "sell", usd: null }));
  assert.equal(analytics.tokensView()[0].usd_out, null, "unknown sells remain unknown independently");
}

{
  const analytics = createLiveAnalytics();
  analytics.record(fill({ side: "sell", ts: 10 }));
  analytics.record(fill({ ts: 100 }));
  const radar = analytics.radarView()[0];
  assert.equal(radar.first_ts, 100, "radar reports the first buy, not an earlier sell");
}

{
  const analytics = createLiveAnalytics();
  analytics.record(fill());
  assert.equal(analytics.radarView()[0].fresh, null, "unknown creation time cannot establish a fresh pool");
}

{
  const analytics = createLiveAnalytics();
  analytics.record(fill({ is_stock: 1 }));
  analytics.record(fill({ ts: 110 }));
  assert.equal(analytics.tokensView()[0].is_stock, 1, "missing later stock metadata preserves a supplied classification");
}

{
  const analytics = createLiveAnalytics({ maxTrackedTokens: 2, maxWalletsPerToken: 2 });
  analytics.record(fill({ token: "old" }));
  analytics.record(fill({ token: "next" }));
  analytics.record(fill({ token: "last" }));
  assert.deepEqual(analytics.tokensView().map((row) => row.token), ["next", "last"], "token observations stay bounded");
  for (const wallet of ["bob", "carol", "dave"]) analytics.record(fill({ token: "last", wallet }));
  assert.equal(analytics.tokensView().find((row) => row.token === "last").buyers, 2, "buyer observations stay bounded");
  analytics.clear(123);
  assert.deepEqual(analytics.tokensView(), []);
  assert.equal(analytics.since, 123);
}

console.log("live analytics regressions passed");
