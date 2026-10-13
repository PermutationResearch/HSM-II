import { createIntradaySeries, recordIntraday, intradayView as evaluateIntraday } from "./stock-intraday.mjs";

// Bounded observations, not complete balances, pool history, or 24-hour totals.
// An unpriced observation makes the affected dollar total unknown.
export function createLiveAnalytics({
  maxTrackedTokens = 3_000,
  maxWalletsPerToken = 400,
  maxPoolsPerToken = 32,
  markSample = 41,
  markFor = () => null,
  intradayEligible = () => true,
} = {}) {
  const tokens = new Map();
  const analytics = {
    since: Math.floor(Date.now() / 1_000), tokens,
    clear(since = Math.floor(Date.now() / 1_000)) { tokens.clear(); analytics.since = since; },
    record, tokensView, flowView, radarView,
    intradayView: (token, now) => evaluateIntraday(tokens.get(token)?.intraday, now),
  };
  const dollars = (value) => value != null && Number.isFinite(Number(value)) && Number(value) >= 0 ? Number(value) : null;
  const trim = (map, limit) => { while (map.size > limit) map.delete(map.keys().next().value); };
  const total = (stat, side) => stat[`${side}Unpriced`] ? null : stat[side];

  function tokenStat(fill) {
    let stat = tokens.get(fill.token);
    if (!stat) {
      stat = {
        token: fill.token, symbol: fill.symbol, name: fill.name,
        isStock: fill.is_stock ?? null,
        usdIn: 0, usdOut: 0, usdInUnpriced: 0, usdOutUnpriced: 0,
        firstTs: fill.ts, lastTs: fill.ts,
        buyers: new Map(), sellers: new Set(), netByWallet: new Map(),
        firstBuy: null, prices: [], pools: new Map(), trades: 0, intraday: null,
      };
      tokens.set(fill.token, stat);
      trim(tokens, maxTrackedTokens);
    }
    stat.symbol = fill.symbol ?? stat.symbol;
    stat.name = fill.name ?? stat.name;
    if (fill.is_stock != null) stat.isStock = fill.is_stock;
    return stat;
  }

  function record(fill) {
    if (!fill.wallet || !fill.token || !["buy", "sell"].includes(fill.side)) return;
    const stat = tokenStat(fill);
    if (intradayEligible(fill.token)) {
      stat.intraday ??= createIntradaySeries();
      recordIntraday(stat.intraday, fill);
    }
    stat.trades += 1;
    const usd = dollars(fill.usd);
    stat.firstTs = Math.min(stat.firstTs, fill.ts);
    stat.lastTs = Math.max(stat.lastTs, fill.ts);
    if (fill.pool_id) {
      const pool = stat.pools.get(fill.pool_id) ?? {
        trades: 0, usd: 0, known_usd: 0, unpriced_trades: 0,
        last_price: null, last_ts: 0, venue: fill.venue ?? null,
      };
      pool.trades += 1;
      if (usd === null) pool.unpriced_trades += 1;
      else pool.known_usd += usd;
      pool.usd = pool.unpriced_trades ? null : pool.known_usd;
      if (fill.ts >= pool.last_ts && Number.isFinite(fill.price) && fill.price > 0) pool.last_price = fill.price;
      pool.last_ts = Math.max(pool.last_ts, fill.ts);
      stat.pools.set(fill.pool_id, pool);
      if (stat.pools.size > maxPoolsPerToken) {
        let smallest = null;
        for (const [id, entry] of stat.pools) {
          if (smallest === null || entry.known_usd < stat.pools.get(smallest).known_usd) smallest = id;
        }
        stat.pools.delete(smallest);
      }
    }
    if (Number.isFinite(fill.price) && fill.price > 0) {
      stat.prices.push(fill.price);
      if (stat.prices.length > markSample) stat.prices.shift();
    }
    const side = fill.side === "buy" ? "usdIn" : "usdOut";
    if (usd === null) stat[`${side}Unpriced`] += 1;
    else stat[side] += usd;

    if (fill.side === "buy") {
      const entry = {
        ts: fill.ts, usd, price: fill.price, handle: fill.handle,
        followers: fill.followers, wallet: fill.wallet, tracked: fill.tracked,
      };
      const previous = stat.buyers.get(fill.wallet);
      if ((!previous && stat.buyers.size < maxWalletsPerToken) || (previous && fill.ts < previous.ts)) {
        stat.buyers.set(fill.wallet, entry);
      }
      // Backfill and the delayed log stream can arrive after newer buys.
      if (!stat.firstBuy || fill.ts < stat.firstBuy.ts) stat.firstBuy = entry;
    } else if (stat.sellers.size < maxWalletsPerToken) stat.sellers.add(fill.wallet);
    const amount = fill.amount == null ? null : Number(fill.amount);
    const previous = stat.netByWallet.get(fill.wallet);
    stat.netByWallet.set(fill.wallet, previous === null || !Number.isFinite(amount)
      ? null : (previous ?? 0) + (fill.side === "buy" ? amount : -amount));
    trim(stat.netByWallet, maxWalletsPerToken);
  }

  function sinceFirstBuyPct(stat) {
    const mark = markFor(stat.token);
    const first = stat.firstBuy?.price;
    if (!mark || !Number.isFinite(first) || first <= 0) return null;
    const change = ((mark - first) / first) * 100;
    return Math.abs(change) > 100_000 ? null : change;
  }

  function heldCount(stat) {
    let held = 0;
    for (const amount of stat.netByWallet.values()) {
      if (amount === null) return null;
      if (amount > 0) held += 1;
    }
    return held;
  }

  function identity(stat) {
    return { token: stat.token, symbol: stat.symbol, name: stat.name, is_stock: stat.isStock };
  }

  function tokensView({ limit = 60 } = {}) {
    return [...tokens.values()].sort((a, b) => b.usdIn - a.usdIn).slice(0, limit).map((stat) => {
      const usdIn = total(stat, "usdIn");
      const usdOut = total(stat, "usdOut");
      return {
        ...identity(stat), traders: new Set([...stat.buyers.keys(), ...stat.sellers]).size,
        buyers: stat.buyers.size, trades: stat.trades, usd_in: usdIn, usd_out: usdOut,
        first_ts: stat.firstTs, last_ts: stat.lastTs, mark: markFor(stat.token),
        net_usd: usdIn === null || usdOut === null ? null : usdIn - usdOut,
        first_buyer: stat.firstBuy, since_first_buy_pct: sinceFirstBuyPct(stat), holders: heldCount(stat),
        liquidity: null, change24: null, volume24: null, pair_url: null, pair_created_at: null,
      };
    });
  }

  function flowView() {
    return [...tokens.values()].filter((stat) => stat.buyers.size >= 2).map((stat) => {
      const lead = stat.firstBuy;
      const rest = [...stat.buyers.values()].filter((entry) => entry.wallet !== lead.wallet).sort((a, b) => a.ts - b.ts);
      return {
        ...identity(stat), lead,
        followers: rest.map((entry) => ({ ...entry, lag_seconds: Math.max(0, entry.ts - lead.ts) })),
        follower_count: rest.length, mark: markFor(stat.token), since_lead_pct: sinceFirstBuyPct(stat),
        total_usd: total(stat, "usdIn"), pair_url: null,
      };
    }).sort((a, b) => b.follower_count - a.follower_count || (b.total_usd ?? 0) - (a.total_usd ?? 0)).slice(0, 40);
  }

  function radarView() {
    return [...tokens.values()].filter((stat) => stat.firstBuy)
      .sort((a, b) => b.firstBuy.ts - a.firstBuy.ts).slice(0, 34).map((stat) => ({
        ...identity(stat), first_ts: stat.firstBuy.ts, buyers: stat.buyers.size,
        usd_in: total(stat, "usdIn"), mark: markFor(stat.token), first_buyer: stat.firstBuy,
        liquidity: null, pair_created_at: null, change24: null, pool_age: null,
        age_at_first_buy: null, pair_url: null, fresh: null,
      }));
  }
  return analytics;
}
