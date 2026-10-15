// Money flow through official stock tokens: decoded DEX swaps (bought / sold /
// net) and issuance (mint / burn) accumulated over a bounded window. Fills are
// the indexer's observed swap legs on sampled blocks; USD is the leg's
// observed estimate, never verified spending. Nothing here fetches.
//
// Evidence rule (AGENTS.md): Bought / Sold / Net / buyer and seller rankings
// count only legs whose pool and wallet settlement were both verified. Every
// other leg is reported apart as "swap legs in / out (unverified)"; it never
// feeds a verified headline number or the buyer / seller rankings. The live board
// and the observed wallet rankings count every leg as estimated in / out.
const ADDRESS = /^0x[0-9a-f]{40}$/i, HASH = /^0x[0-9a-f]{64}$/i, ZERO = '0x' + '0'.repeat(64);
const TRANSFER = '0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef';
const finite = value => typeof value === 'number' && Number.isFinite(value);
const money = () => ({ buy_usd: 0, sell_usd: 0, buys: 0, sells: 0, unpriced: 0 });
const legs = () => ({ in_usd: 0, out_usd: 0, in_legs: 0, out_legs: 0, unpriced: 0, legs: 0 });
const blockOf = value => { const n = typeof value === 'string' ? Number(value) : value; return Number.isSafeInteger(n) && n >= 0 ? n : null; };

const QUOTE_EVENT_TOLERANCE_SECONDS = 120;
const positive = value => finite(value) && value > 0;
const LIVE_WINDOWS = [['m5', 300], ['m15', 900], ['h1', 3600]], LIVE_SERIES_BUCKETS = 24;

/**
 * Live board: every observed leg, verified or pending, relative to `time` and independent of the selected window.
 * These are estimates for spotting activity; the verified-only headline fields never read from here.
 */
function liveFlow(rows, time, bucketSeconds) {
  const open = () => ({ in_usd: 0, out_usd: 0, legs: 0, unpriced: 0, wallets: new Set() });
  const close = w => ({ in_usd: w.in_usd, out_usd: w.out_usd, net_usd: w.in_usd - w.out_usd, legs: w.legs, unpriced: w.unpriced, wallets: w.wallets.size });
  const first = (Math.floor(time / bucketSeconds) - LIVE_SERIES_BUCKETS + 1) * bucketSeconds, horizon = Math.min(first, time - 1800);
  const byToken = new Map(), totals = { m5: open(), m15: open(), h1: open() };
  for (const fill of rows) {
    if (fill.ts < horizon) continue;
    let s = byToken.get(fill.token);
    if (!s) {
      s = { m5: open(), m15: open(), prev_m15: open(), h1: open(), largest_m15: null,
        series: Array.from({ length: LIVE_SERIES_BUCKETS }, (_, i) => ({ ts: first + i * bucketSeconds, in_usd: 0, out_usd: 0, legs: 0, unpriced: 0 })) };
      byToken.set(fill.token, s);
    }
    const age = time - fill.ts, side = fill.side === 'buy' ? 'in_usd' : 'out_usd';
    const add = w => { w.legs++; if (fill.wallet) w.wallets?.add(fill.wallet); if (fill.usd === null) w.unpriced++; else w[side] += fill.usd; };
    for (const [key, seconds] of LIVE_WINDOWS) if (age < seconds) { add(s[key]); add(totals[key]); }
    if (age >= 900 && age < 1800) add(s.prev_m15);
    const index = Math.floor((fill.ts - first) / bucketSeconds);
    if (index >= 0 && index < LIVE_SERIES_BUCKETS) add(s.series[index]);
    if (age < 900 && fill.usd !== null && !(s.largest_m15?.usd >= fill.usd)) s.largest_m15 = { usd: fill.usd, side: fill.side, ts: fill.ts, tx: fill.tx, verified: fill.verified };
  }
  const stocks = new Map([...byToken].map(([token, s]) => [token, {
    m5: close(s.m5), m15: close(s.m15), prev_m15: close(s.prev_m15), h1: close(s.h1), largest_m15: s.largest_m15,
    series: s.series.map(b => ({ ts: b.ts, in_usd: b.in_usd, out_usd: b.out_usd, net_usd: b.in_usd - b.out_usd, legs: b.legs, unpriced: b.unpriced })),
  }]));
  return { stocks, summary: { as_of: time, bucket_seconds: bucketSeconds, series_from: first, m5: close(totals.m5), m15: close(totals.m15), h1: close(totals.h1) } };
}

/**
 * Insertion-ordered rows evicted oldest-first. Rows arrive roughly in time order, so the Map's own order is the
 * eviction order and pruning pops from the front in amortised O(1). Only out-of-order input flips `ordered` off;
 * the next prune then re-sorts once (throttled to `rebuildSeconds`, or when over the cap, evicting `slack` extra
 * rows so an out-of-order stream does not re-sort on every ingest).
 */
export function createRollingWindow({ maxAgeSeconds, maxSize, rebuildSeconds = 60, slackFraction = 0.05 } = {}) {
  let map = new Map(), tail = -Infinity, ordered = true, lastRebuild = -Infinity;
  const slack = Math.floor(maxSize * slackFraction);
  function set(key, row) {
    const previous = map.get(key);
    if (previous === undefined ? row.ts < tail : previous.ts !== row.ts) ordered = false;
    if (row.ts > tail) tail = row.ts;
    map.set(key, row);
  }
  function rebuild(time) {
    map = new Map([...map].sort((a, b) => a[1].ts - b[1].ts || String(a[0]).localeCompare(String(b[0]))));
    tail = map.size ? [...map.values()].at(-1).ts : -Infinity; ordered = true; lastRebuild = time;
  }
  function prune(time) {
    const cutoff = time - maxAgeSeconds;
    let rebuilt = false;
    if (!ordered && (map.size > maxSize || time - lastRebuild >= rebuildSeconds)) { rebuild(time); rebuilt = true; }
    if (ordered) for (const [key, row] of map) { if (row.ts >= cutoff) break; map.delete(key); }
    if (map.size > maxSize) {
      // Ordered here: either it was, or the rebuild above made it so.
      let excess = map.size - maxSize + (rebuilt ? slack : 0);
      for (const key of map.keys()) { if (excess-- <= 0) break; map.delete(key); }
    }
  }
  return { set, get: key => map.get(key), delete: key => map.delete(key), prune, values: () => map.values(), get size() { return map.size; },
    dropWhere(predicate) { let n = 0; for (const [key, row] of map) if (predicate(row)) { map.delete(key); n++; } return n; } };
}

export function createStockFlow({ maxAgeSeconds = 24 * 3600, maxFills = 50_000, maxIssuance = 20_000, bucketSeconds = 300, now = () => Math.floor(Date.now() / 1000) } = {}) {
  const fills = createRollingWindow({ maxAgeSeconds, maxSize: maxFills }), issuance = createRollingWindow({ maxAgeSeconds, maxSize: maxIssuance });
  let ingested = 0, collectingSince = null, unkeyed = 0;
  const prune = time => { fills.prune(time); issuance.prune(time); };
  /** Observed swap legs for official stock tokens; symbolFor(token) -> symbol or null decides admission. */
  function ingestFills(input = [], symbolFor = () => null) {
    const time = now();
    if (collectingSince === null) collectingSince = time;
    for (const fill of Array.isArray(input) ? input : []) {
      if (!fill || typeof fill.id !== 'string' || !ADDRESS.test(fill.token || '') || !['buy', 'sell'].includes(fill.side)
        || !finite(fill.ts) || fill.ts <= 0 || fill.ts > time + 60) continue;
      const token = fill.token.toLowerCase(), symbol = symbolFor(token);
      if (typeof symbol !== 'string' || !symbol) continue;
      const next = { id: fill.id, ts: fill.ts, token, symbol, side: fill.side, block: blockOf(fill.block),
        usd: finite(fill.usd) && fill.usd >= 0 ? fill.usd : null, amount: finite(fill.amount) && fill.amount >= 0 ? fill.amount : null,
        wallet: ADDRESS.test(fill.wallet || '') ? fill.wallet.toLowerCase() : null, tx: HASH.test(fill.tx || '') ? fill.tx.toLowerCase() : null,
        verified: fill.pool_verified === true && fill.wallet_settlement_verified === true, canonicality: typeof fill.canonicality === 'string' ? fill.canonicality : 'unconfirmed',
        // How the USD value was reached; candles use it to skip swaps priced through thin pools.
        priced: typeof fill.priced === 'string' ? fill.priced : null, quote_token: ADDRESS.test(fill.quote_token || '') ? fill.quote_token.toLowerCase() : null,
        pool_id: typeof fill.pool_id === 'string' ? fill.pool_id.toLowerCase() : null };
      // A repeated id never downgrades evidence it already carries.
      if (fills.get(fill.id)?.verified && !next.verified) continue;
      fills.set(fill.id, next);
      ingested++;
    }
    prune(time);
  }
  /**
   * Raw Transfer logs of one block; issuerFor(address) -> {symbol, decimals} or null. Mints and burns only.
   * Dedupe key: `log.key`, else transactionHash:logIndex; a log carrying neither cannot be deduplicated.
   * options.priceFor(token) -> per-token USD is consulted at ingest, and only for an event no older than two
   * minutes, so an old block is never priced at today's quote.
   */
  function ingestTransfers(ts, logs = [], issuerFor = () => null, { priceFor = () => null, blockNumber = null } = {}) {
    if (!finite(ts) || ts <= 0) return;
    const time = now();
    for (const log of Array.isArray(logs) ? logs : []) {
      const topics = log?.topics;
      if (!Array.isArray(topics) || topics.length !== 3 || String(topics[0]).toLowerCase() !== TRANSFER || !ADDRESS.test(log.address || '')) continue;
      const issuer = issuerFor(String(log.address).toLowerCase());
      if (!issuer || typeof issuer.symbol !== 'string') continue;
      const from = String(topics[1]).toLowerCase(), to = String(topics[2]).toLowerCase();
      const kind = from === ZERO && to !== ZERO ? 'mint' : to === ZERO && from !== ZERO ? 'burn' : null;
      if (!kind) continue;
      let amount;
      try { amount = Number(BigInt(log.data)) / 10 ** (Number.isInteger(issuer.decimals) ? issuer.decimals : 18); } catch { continue; }
      if (!finite(amount) || amount <= 0) continue;
      const tx = HASH.test(log.transactionHash || '') ? log.transactionHash.toLowerCase() : null;
      const index = log.logIndex === undefined || log.logIndex === null ? null : blockOf(log.logIndex);
      const key = typeof log.key === 'string' && log.key ? log.key : tx && index !== null ? `${tx}:${index}` : null;
      const token = String(log.address).toLowerCase();
      let price = null;
      if (time - ts <= QUOTE_EVENT_TOLERANCE_SECONDS) { const mid = priceFor(token); if (positive(mid)) price = mid; }
      issuance.set(key ?? `#${unkeyed++}`, { ts, token, symbol: issuer.symbol, kind, amount, tx, block: blockOf(log.blockNumber) ?? blockOf(blockNumber), price_usd: price });
    }
    prune(time);
  }
  /** Reorg: forget every fill and issuance event at or above blockNumber. Rows without a block cannot be matched. */
  function dropFromBlock(blockNumber) {
    const from = blockOf(blockNumber);
    if (from === null) return { fills: 0, issuance: 0 };
    return { fills: fills.dropWhere(row => row.block !== null && row.block >= from), issuance: issuance.dropWhere(row => row.block !== null && row.block >= from) };
  }
  function view(time = now(), { maxAgeSeconds: windowSeconds = maxAgeSeconds, quoteFor = () => null } = {}) {
    prune(time);
    const since = time - Math.max(60, Math.min(maxAgeSeconds, Number(windowSeconds) || maxAgeSeconds));
    const list = [...fills.values()].filter(f => f.ts >= since).sort((a, b) => a.ts - b.ts || a.id.localeCompare(b.id));
    const totals = { ...money(), trades: 0, buyers: new Set(), sellers: new Set(), stocks: new Set(), volume_usd: 0, unverified: legs() };
    const stocks = new Map(), buckets = new Map(), wallets = new Map(), observedWallets = new Map();
    const hourAgo = time - 3600, twoHoursAgo = time - 7200;
    for (const fill of list) {
      const side = fill.side === 'buy' ? 'buy' : 'sell';
      if (fill.wallet) {
        // Every observed leg, verified or pending: estimated in / out per wallet, never "bought" / "sold".
        let o = observedWallets.get(fill.wallet);
        if (!o) { o = { wallet: fill.wallet, in_usd: 0, out_usd: 0, legs: 0, verified_legs: 0, unpriced: 0, stocks: new Set(), last_ts: 0 }; observedWallets.set(fill.wallet, o); }
        o.legs++; if (fill.verified) o.verified_legs++; o.stocks.add(fill.symbol); o.last_ts = Math.max(o.last_ts, fill.ts);
        if (fill.usd === null) o.unpriced++; else o[side === 'buy' ? 'in_usd' : 'out_usd'] += fill.usd;
      }
      let stock = stocks.get(fill.token);
      if (!stock) { stock = { token: fill.token, symbol: fill.symbol, ...money(), trades: 0, buyers: new Set(), sellers: new Set(), last_ts: null, last_observed_ts: null, last_hour: money(), previous_hour: money(), unverified: legs() }; stocks.set(fill.token, stock); }
      stock.symbol = fill.symbol;
      stock.last_observed_ts = Math.max(stock.last_observed_ts ?? 0, fill.ts);
      const start = Math.floor(fill.ts / bucketSeconds) * bucketSeconds;
      let bucket = buckets.get(start);
      if (!bucket) { bucket = { ts: start, ...money(), trades: 0, unverified_legs: 0, unverified_in_usd: 0, unverified_out_usd: 0, unverified_unpriced: 0 }; buckets.set(start, bucket); }
      if (!fill.verified) {
        // Observed leg without verified pool + wallet settlement: reported apart, never a headline flow.
        bucket.unverified_legs++;
        if (fill.usd === null) bucket.unverified_unpriced++;
        else bucket[side === 'buy' ? 'unverified_in_usd' : 'unverified_out_usd'] += fill.usd;
        for (const target of [totals.unverified, stock.unverified]) {
          target.legs++; target[side === 'buy' ? 'in_legs' : 'out_legs']++;
          if (fill.usd === null) target.unpriced++; else target[side === 'buy' ? 'in_usd' : 'out_usd'] += fill.usd;
        }
        continue;
      }
      stock.trades++; stock.last_ts = Math.max(stock.last_ts ?? 0, fill.ts); bucket.trades++; totals.trades++;
      const hour = fill.ts >= hourAgo ? stock.last_hour : fill.ts >= twoHoursAgo ? stock.previous_hour : null;
      for (const target of [totals, stock, bucket, hour].filter(Boolean)) {
        target[`${side}s`]++;
        if (fill.usd === null) target.unpriced++; else target[`${side}_usd`] += fill.usd;
      }
      if (fill.usd !== null) totals.volume_usd += fill.usd;
      totals.stocks.add(fill.token);
      if (fill.wallet) {
        (side === 'buy' ? totals.buyers : totals.sellers).add(fill.wallet); (side === 'buy' ? stock.buyers : stock.sellers).add(fill.wallet);
        let w = wallets.get(fill.wallet);
        if (!w) { w = { wallet: fill.wallet, ...money(), trades: 0, stocks: new Set(), last_ts: 0 }; wallets.set(fill.wallet, w); }
        w.trades++; w.stocks.add(fill.symbol); w.last_ts = Math.max(w.last_ts, fill.ts); w[`${side}s`]++;
        if (fill.usd === null) w.unpriced++; else w[`${side}_usd`] += fill.usd;
      }
    }
    const net = m => m.buy_usd - m.sell_usd, live = liveFlow(fills.values(), time, bucketSeconds);
    const stockRows = [...stocks.values()].map(s => ({
      token: s.token, symbol: s.symbol, buy_usd: s.buy_usd, sell_usd: s.sell_usd, net_usd: net(s), volume_usd: s.buy_usd + s.sell_usd,
      trades: s.trades, buys: s.buys, sells: s.sells, unpriced: s.unpriced, verified_trades: s.trades,
      unverified_legs: s.unverified.legs, unverified_in_usd: s.unverified.in_usd, unverified_out_usd: s.unverified.out_usd, unverified_unpriced: s.unverified.unpriced,
      buyers: s.buyers.size, sellers: s.sellers.size, last_ts: s.last_ts, last_observed_ts: s.last_observed_ts,
      share_pct: totals.volume_usd > 0 ? (s.buy_usd + s.sell_usd) / totals.volume_usd * 100 : null,
      net_usd_1h: net(s.last_hour), net_usd_prev_1h: net(s.previous_hour), volume_usd_1h: s.last_hour.buy_usd + s.last_hour.sell_usd, volume_usd_prev_1h: s.previous_hour.buy_usd + s.previous_hour.sell_usd,
      delta_net_1h: net(s.last_hour) - net(s.previous_hour), live: live.stocks.get(s.token) ?? null,
    })).sort((a, b) => (b.volume_usd + b.unverified_in_usd + b.unverified_out_usd) - (a.volume_usd + a.unverified_in_usd + a.unverified_out_usd) || (b.trades + b.unverified_legs) - (a.trades + a.unverified_legs) || a.symbol.localeCompare(b.symbol));
    // Issuance is priced at event time or not at all: a stored ingest-time price, else the supplied quote for an
    // event still inside the tolerance (memoised, so a row never flips between priced and dash as it ages).
    const issued = [...issuance.values()].filter(e => e.ts >= since), issuanceByStock = new Map();
    for (const e of issued) {
      let row = issuanceByStock.get(e.token);
      if (!row) { row = { token: e.token, symbol: e.symbol, minted: 0, burned: 0, mints: 0, burns: 0, minted_usd: 0, burned_usd: 0, unpriced_events: 0, priced: true }; issuanceByStock.set(e.token, row); }
      if (e.price_usd === null && Math.abs(time - e.ts) <= QUOTE_EVENT_TOLERANCE_SECONDS) { const mid = quoteFor(e.token); if (positive(mid)) e.price_usd = mid; }
      row[e.kind === 'mint' ? 'minted' : 'burned'] += e.amount; row[e.kind === 'mint' ? 'mints' : 'burns']++;
      if (e.price_usd !== null) row[e.kind === 'mint' ? 'minted_usd' : 'burned_usd'] += e.amount * e.price_usd; else { row.priced = false; row.unpriced_events++; }
    }
    const issuanceRows = [...issuanceByStock.values()].map(r => ({ ...r, net_usd: r.priced ? r.minted_usd - r.burned_usd : null })).sort((a, b) => (b.minted_usd + b.burned_usd) - (a.minted_usd + a.burned_usd) || a.symbol.localeCompare(b.symbol));
    const walletRows = [...wallets.values()].map(w => ({ wallet: w.wallet, buy_usd: w.buy_usd, sell_usd: w.sell_usd, net_usd: net(w), trades: w.trades, buys: w.buys, sells: w.sells, unpriced: w.unpriced, stocks: [...w.stocks].sort(), last_ts: w.last_ts }));
    const observedRows = [...observedWallets.values()].map(o => ({ ...o, net_usd: o.in_usd - o.out_usd, stocks: [...o.stocks].sort() }));
    const unpricedIssuance = issuanceRows.reduce((s, r) => s + r.unpriced_events, 0);
    return {
      schema: 'stock-flow/v1', chain_id: 4663, generated_at: time,
      window: { since, window_seconds: time - since, max_age_seconds: maxAgeSeconds, bucket_seconds: bucketSeconds, from: list[0]?.ts ?? null, to: list.at(-1)?.ts ?? null, retained_fills: fills.size, ingested_fills: ingested, collecting_since: collectingSince },
      totals: { buy_usd: totals.buy_usd, sell_usd: totals.sell_usd, net_usd: net(totals), volume_usd: totals.volume_usd, trades: totals.trades, buys: totals.buys, sells: totals.sells, unpriced: totals.unpriced,
        verified_trades: totals.trades, legs_observed: list.length, buyers: totals.buyers.size, sellers: totals.sellers.size, stocks_traded: totals.stocks.size,
        unverified: { ...totals.unverified },
        buy_share_pct: totals.volume_usd > 0 ? totals.buy_usd / totals.volume_usd * 100 : null,
        top3_share_pct: totals.volume_usd > 0 ? [...stockRows].sort((a, b) => b.volume_usd - a.volume_usd).slice(0, 3).reduce((s, r) => s + r.volume_usd, 0) / totals.volume_usd * 100 : null,
        minted_usd: issuanceRows.reduce((s, r) => s + r.minted_usd, 0), burned_usd: issuanceRows.reduce((s, r) => s + r.burned_usd, 0), issuance_unpriced: unpricedIssuance,
        mints: issued.filter(e => e.kind === 'mint').length, burns: issued.filter(e => e.kind === 'burn').length },
      live: live.summary,
      buckets: [...buckets.values()].map(b => ({ ...b, net_usd: net(b) })).sort((a, b) => a.ts - b.ts),
      stocks: stockRows,
      most_bought: [...stockRows].filter(r => r.buy_usd > 0).sort((a, b) => b.buy_usd - a.buy_usd || a.symbol.localeCompare(b.symbol)).slice(0, 10),
      most_sold: [...stockRows].filter(r => r.sell_usd > 0).sort((a, b) => b.sell_usd - a.sell_usd || a.symbol.localeCompare(b.symbol)).slice(0, 10),
      net_delta: [...stockRows].filter(r => r.net_usd !== 0).sort((a, b) => Math.abs(b.net_usd) - Math.abs(a.net_usd) || a.symbol.localeCompare(b.symbol)).slice(0, 12),
      top_buyers: walletRows.filter(w => w.buy_usd > 0).sort((a, b) => b.buy_usd - a.buy_usd || a.wallet.localeCompare(b.wallet)).slice(0, 8),
      top_sellers: walletRows.filter(w => w.sell_usd > 0).sort((a, b) => b.sell_usd - a.sell_usd || a.wallet.localeCompare(b.wallet)).slice(0, 8),
      top_observed_in: observedRows.filter(w => w.in_usd > 0).sort((a, b) => b.in_usd - a.in_usd || a.wallet.localeCompare(b.wallet)).slice(0, 8),
      top_observed_out: observedRows.filter(w => w.out_usd > 0).sort((a, b) => b.out_usd - a.out_usd || a.wallet.localeCompare(b.wallet)).slice(0, 8),
      issuance: issuanceRows,
      note: 'Bought, sold, net and the buyer and seller rankings count only observed swap legs whose pool and wallet settlement were both verified, on sampled blocks since this server started. Other legs are shown apart as unverified swap legs in / out and never enter those numbers. The live board (5 minutes, 15 minutes, 1 hour and the 2-hour series) counts every observed leg, verified or pending, as an estimate. USD values are observed estimates from the leg’s quote token, not verified spending. Wallets are transaction senders or inferred counterparties, not authenticated owners; the observed wallet rankings count every leg, verified or pending, as estimated in / out, not as purchases or sales. Mints and burns are issuance events priced at the Robinhood per-token midpoint when the event was observed; an event without one is unpriced. This is not complete chain volume and not Robinhood app order flow.',
    };
  }
  // Copies, so a reader (the agent candle tool) can never change what the flow board counts.
  return { ingestFills, ingestTransfers, dropFromBlock, view, size: () => ({ fills: fills.size, issuance: issuance.size }), fills: () => [...fills.values()].map(row => ({ ...row })) };
}
