import { authenticatedIssuer } from './official-stocks.mjs';
import { tokenMultiplier } from './stock-quotes.mjs';
import { intradayView } from "./stock-intraday.mjs";

const ADDRESS = /^0x[0-9a-f]{40}$/;
const confirmedBuy = (fill) => fill?.side === "buy"
  && fill.origin === "live-rpc"
  && fill.pool_verified === true
  && fill.wallet_settlement_verified === true
  && fill.wallet_source === "tx-sender"
  && ["safe", "finalized"].includes(fill.canonicality)
  && ADDRESS.test(String(fill.wallet || "").toLowerCase())
  && ADDRESS.test(String(fill.token || "").toLowerCase());
const finite = (value) => value !== null && value !== undefined && Number.isFinite(Number(value));

// This is deliberately a behaviour screen, not a trader ranking. It only
// admits direct, confirmed wallet settlements into contracts our own probe has
// identified as equities. Provider handles and inferred counterparties cannot
// establish that a wallet is regularly buying stocks.
export function composeStockBuyers({ fills = [], isVerifiedStock = () => false, observedSince = null } = {}) {
  const wallets = new Map();
  for (const fill of fills) {
    const token = String(fill?.token || "").toLowerCase();
    const wallet = String(fill?.wallet || "").toLowerCase();
    if (!confirmedBuy(fill) || !isVerifiedStock(token)) continue;
    let entry = wallets.get(wallet);
    if (!entry) {
      entry = { wallet, transactions: new Map(), tokens: new Map(), known_spend_usd: 0, has_unpriced: false, latest_ts: null };
      wallets.set(wallet, entry);
    }
    // A route can produce several decoded legs. It counts as one purchase
    // decision per token/transaction, while every unpriced leg still makes the
    // observed-spend total unavailable.
    const tx = String(fill.tx || fill.id || "").toLowerCase();
    const purchaseKey = `${tx}:${token}`;
    if (entry.transactions.has(purchaseKey)) continue;
    const spend = finite(fill.usd) && Number(fill.usd) >= 0 ? Number(fill.usd) : null;
    entry.transactions.set(purchaseKey, true);
    entry.tokens.set(token, { token, symbol: typeof fill.symbol === "string" ? fill.symbol : null });
    if (spend === null) entry.has_unpriced = true;
    else entry.known_spend_usd += spend;
    if (!finite(entry.latest_ts) || Number(fill.ts) > entry.latest_ts) entry.latest_ts = finite(fill.ts) ? Number(fill.ts) : null;
  }
  const rows = [...wallets.values()]
    .filter((entry) => entry.transactions.size >= 2)
    .map((entry) => ({
      wallet: entry.wallet,
      stock_buy_transactions: entry.transactions.size,
      distinct_stocks: entry.tokens.size,
      observed_spend_usd: entry.has_unpriced ? null : entry.known_spend_usd,
      latest_buy_ts: entry.latest_ts,
      stocks: [...entry.tokens.values()].sort((a, b) => String(a.symbol || a.token).localeCompare(String(b.symbol || b.token))),
    }))
    .sort((a, b) => b.stock_buy_transactions - a.stock_buy_transactions || b.distinct_stocks - a.distinct_stocks || (b.latest_buy_ts || 0) - (a.latest_buy_ts || 0) || a.wallet.localeCompare(b.wallet));
  return {
    schema: "stock-buyers/v1",
    observed_since: observedSince,
    rows,
    coverage: {
      qualified_wallets: rows.length,
      note: "Observed repeat buyers only: at least two confirmed, direct wallet purchases of contract-checked equities in retained history. This does not show complete wallet activity, holdings, or investment performance.",
    },
  };
}

// Contract identity admits a stock. A ticker, issuer-looking name, or oracle
// feed on its own never does. This composer uses held evidence; no RPC fan-out.
export function composeStocks({
  issuers = [], authenticatedIssuers = [], metadata = new Map(), equity = new Map(), observations = [],
  oracleProbeFor = token => equity.get(token), hasOracleFeed = () => true,
  quoteFor = () => null, oracleFor = () => null, poolsFor = () => 0, intradayFor = () => intradayView(),
  quoteMomentumFor = () => null, activityEventsFor = () => null,
  now = Math.floor(Date.now() / 1000), headLive = false, observedSince = now, catalog = null,
} = {}) {
  const known = new Map(issuers.map((entry) => [entry.address, entry]));
  for (const [token, probe] of equity) {
    if (!probe?.equity || known.has(token)) continue;
    const meta = metadata.get(token);
    if (meta?.resolved && meta.symbol) known.set(token, { ...meta, address: token, proved_at: null });
  }
  for (const entry of authenticatedIssuers) known.set(entry.address, entry);
  const trusted = new Map(authenticatedIssuers.filter(entry => authenticatedIssuer(entry.address, entry, now)).map(entry => [entry.address, entry]));
  const observed = new Map(observations.map((row) => [row.token, row]));
  const number = (value) => value !== null && value !== undefined && Number.isFinite(Number(value)) ? Number(value) : null;
  const rows = [...known.values()].filter((entry) => /^0x[0-9a-f]{40}$/.test(entry.address)).map((entry) => {
    const token = entry.address;
    const identity = trusted.get(token);
    const activity = observed.get(token);
    const probe = oracleProbeFor(token);
    // A remembered identity survives restarts; the current oracle pause state
    // must still be known before joining an oracle reference to that token.
    const oracle = identity && probe?.equity && probe.oracle_paused === false ? oracleFor(entry.symbol) : null;
    const price = activity ? number(activity.mark) : null;
    // Chainlink equity feeds price one share. A token is `multiplier` shares, converted with the same official-catalog
    // gate the quotes use (fresh metadata, no effective corporate action). Without it the oracle stays per share.
    const reference = number(oracle?.usd_approx);
    const oracleConversion = reference !== null && identity
      ? tokenMultiplier(identity, { now, asOf: number(oracle?.updated_at) ?? now }) : { multiplier: null, status: 'multiplier_unavailable' };
    const oracleTokenUsd = reference !== null && oracleConversion.multiplier !== null ? reference * oracleConversion.multiplier : null;
    const oracleUsd = oracleTokenUsd ?? reference, oracleUnit = reference === null ? null : oracleTokenUsd !== null ? 'token' : 'share';
    const quote = identity ? quoteFor(token) : null;
    const tokenQuote = quote?.status === "available" ? number(quote.token_mid_usd) : null;
    const shareQuote = quote?.status === "available" ? number(quote.underlying_mid_usd) : null;
    const oracleFresh = oracle?.stale === false;
    // A per-token price outranks a per-share one; every per-share fallback says so in display_price_unit.
    const picked = [[tokenQuote, "token_quote", "token"], [oracleFresh && oracleUnit === 'token' ? oracleUsd : null, "oracle", "token"],
      [shareQuote, "share_quote", "share"], [oracleFresh && oracleUnit === 'share' ? oracleUsd : null, "oracle", "share"], [price, "observed", "token"]]
      .find(([value]) => value !== null);
    const displayPrice = picked?.[0] ?? null, displayKind = picked?.[1] ?? "unavailable", displayUnit = picked?.[2] ?? null;
    const buy = activity ? number(activity.usd_in) : null;
    const sell = activity ? number(activity.usd_out) : null;
    // Quote-derived momentum is only attached to authenticated issuers: a candidate has no Robinhood quote identity.
    const quoteMomentum = identity ? quoteMomentumFor(token) : null;
    const activityEvents = identity ? activityEventsFor(token) : null;
    return {
      ...intradayFor(token),
      quote_status: 'unavailable', quote_points: 0, quote_since: null, quote_asof: null, quote_coverage_minutes: 0, quote_move_5m_pct: null, quote_move_15m_pct: null, quote_move_60m_pct: null, quote_span_5m_seconds: null, quote_span_15m_seconds: null, quote_span_60m_seconds: null, quote_volatility_1m_pct: null, quote_note: null,
      ...(quoteMomentum && typeof quoteMomentum === 'object' ? quoteMomentum : {}),
      activity_events_1h: Number.isInteger(activityEvents) && activityEvents >= 0 ? activityEvents : null,
      token, symbol: entry.symbol, name: entry.name ?? null,
      identity_status: identity ? "verified" : "candidate",
      issuer_source: identity?.source ?? null, asset_status: entry.asset_status ?? null,
      verified_at: identity?.fetched_at ?? null,
      trade_price_status: price !== null ? "observed" : activity?.trades > 0 ? "no_recent_priced_trade" : "no_observed_trades",
      oracle_status: !identity ? "issuer_unverified" : !hasOracleFeed(entry.symbol) ? "no_feed" : !probe?.equity || probe.oracle_paused == null ? "contract_state_unavailable"
        : probe.oracle_paused ? "paused" : reference === null ? "round_unavailable" : oracle?.stale ? "stale" : "available",
      display_price_usd: displayPrice, display_price_kind: displayKind, display_price_unit: displayUnit,
      token_conversion_status: quote?.token_conversion_status ?? null,
      display_price_at: ["token_quote","share_quote"].includes(displayKind) ? quote.generated_at : displayKind === "oracle" ? oracle.updated_at : activity?.last_ts ?? null,
      reference_quote: quote,
      trade_price_usd: price, trade_ts: activity?.last_ts ?? null,
      oracle_usd: oracleUsd, oracle_unit: oracleUnit, oracle_share_usd: reference, oracle_multiplier: oracleUnit === 'token' ? oracleConversion.multiplier : null, oracle_conversion_status: reference === null ? null : oracleConversion.status, oracle_updated_at: oracle?.updated_at ?? null,
      oracle_stale: oracle?.stale ?? null, oracle_paused: probe?.oracle_paused ?? null,
      observed_volume_usd: buy === null || sell === null ? null : buy + sell,
      buy_usd: buy, sell_usd: sell, net_usd: activity ? number(activity.net_usd) : null,
      observed_trades: activity?.trades ?? 0, buyers: activity?.buyers ?? 0, pools: poolsFor(token),
      // Only a per-token trade price against a per-token oracle; a per-share oracle cannot be compared with it.
      trade_vs_oracle_pct: price !== null && oracleTokenUsd > 0 && oracle?.stale === false
        ? (price / oracleTokenUsd - 1) * 100 : null,
    };
  }).sort((a, b) => a.symbol.localeCompare(b.symbol) || a.token.localeCompare(b.token));
  return {
    schema: "stocks/v1", chain_id: 4663, generated_at: now, head_live: headLive,
    observed_since: observedSince,
    coverage: {
      verified_contracts: rows.filter(row => row.identity_status === "verified").length,
      candidate_contracts: rows.filter(row => row.identity_status !== "verified").length,
      observed_contracts: rows.filter((row) => row.identity_status === "verified" && row.observed_trades > 0).length,
      catalog,
      note: "Verified stocks match exact chain/address entries in Robinhood’s official asset directory. Catalog freshness is reported separately. Unauthenticated candidates are excluded from verified stocks and portfolio inputs. Activity covers this indexer's retained observations, not 24h totals. Trade prices are observed medians estimated using stablecoin anchors at $1; Chainlink oracle prices are separate references and are per share: they are converted to per token only with a current official-catalog multiplier, otherwise they stay per share and are not compared with trades. Missing values remain unknown.",
    }, rows: rows.filter(row => row.identity_status === "verified"),
    candidates: rows.filter(row => row.identity_status !== "verified"),
  };
}
