// Hyperliquid perpetuals (2026-11-08): recent trades, funding (current, history and the predicted rates Hyperliquid
// publishes for Binance and Bybit too), open interest with mark and oracle prices, and a held live feed over its public
// WebSocket. Public endpoints, no key. Main-dex coins are plain (BTC); builder markets carry their prefix (xyz:GOLD).
const INFO = 'https://api.hyperliquid.xyz/info';
const WS = 'wss://api.hyperliquid.xyz/ws';
const COIN = /^(?:[a-z]{2,10}:)?[A-Z0-9]{1,20}$/;
const num = v => { const n = v == null || v === '' ? NaN : Number(v); return Number.isFinite(n) ? n : null; };
// Rates are decimals per payment; the *_pct fields are the same figures in percent, so an answer can cite a percentage.
const pct = v => (v === null || v === undefined ? null : Math.round(v * 100 * 1e8) / 1e8);

export function checkCoin(coin) {
  const raw = String(coin ?? '').trim(), c = raw.includes(':') ? `${raw.split(':')[0].toLowerCase()}:${raw.split(':')[1].toUpperCase()}` : raw.toUpperCase();
  if (!COIN.test(c)) throw new Error('coin must be a Hyperliquid perpetual such as BTC, ETH or xyz:GOLD');
  return c;
}

export function createHyperliquidPerps({ fetchImpl = fetch, now = () => Date.now(), WebSocketImpl = globalThis.WebSocket, idleMs = 15 * 60_000 } = {}) {
  async function info(body) {
    const response = await fetchImpl(INFO, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body), signal: AbortSignal.timeout(10000) });
    if (!response.ok) throw new Error(`Hyperliquid returned HTTP ${response.status}`);
    return response.json();
  }

  /** Recent trades with the aggressor side, and the buy/sell split of their notional. */
  async function trades({ coin, limit = 50 } = {}) {
    const c = checkCoin(coin), rows = (await info({ type: 'recentTrades', coin: c })) || [];
    const out = rows.map(t => ({ time: Math.floor(Number(t.time) / 1000), side: t.side === 'B' ? 'buy' : 'sell', price: num(t.px), size: num(t.sz) }))
      .filter(t => t.price !== null && t.size !== null).map(t => ({ ...t, notional: Math.round(t.price * t.size * 100) / 100 })).sort((a, b) => b.time - a.time).slice(0, Math.min(Math.max(limit, 1), 200));
    const sum = side => out.filter(t => t.side === side).reduce((n, t) => n + t.notional, 0), volume = out.reduce((n, t) => n + t.size, 0);
    return { kind: 'perp_trades', venue: 'hyperliquid', source: 'Hyperliquid public trades', symbol: c, observed_at: Math.floor(now() / 1000), trades: out,
      buy_notional: Math.round(sum('buy') * 100) / 100, sell_notional: Math.round(sum('sell') * 100) / 100, vwap: volume ? Math.round(out.reduce((n, t) => n + t.price * t.size, 0) / volume * 100) / 100 : null,
      note: 'The most recent public fills on Hyperliquid (it returns a short window); side is the aggressor. Not a full tape.' };
  }

  /** Funding now (hourly on Hyperliquid), its recent history, and predicted rates for Binance and Bybit, each annualized. */
  async function funding({ coin, days = 7 } = {}) {
    const c = checkCoin(coin), span = Math.min(Math.max(Number.isInteger(days) ? days : 7, 1), 90), end = now(), start = end - span * 86400_000;
    // Time-range reads cap at 500 rows; fundingHistory accepts inclusive millisecond bounds.
    // https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/info-endpoint
    const readHistory = async () => {
      const payments = new Map();let cursor = start, pages = 0, invalid = 0;
      while (cursor <= end) {
        const page = await info({ type: 'fundingHistory', coin: c, startTime: cursor, endTime: end });
        if (!Array.isArray(page)) throw Error('Hyperliquid returned invalid funding history');
        pages += 1;let latest = null;
        for (const h of page) {
          const timestamp = num(h.time), rate = num(h.fundingRate);
          if (!Number.isSafeInteger(timestamp) || timestamp < cursor || timestamp > end) { invalid += 1;continue; }
          latest = Math.max(latest ?? timestamp, timestamp);
          if (rate === null) { invalid += 1;continue; }
          payments.set(timestamp, { time: Math.floor(timestamp / 1000), rate, premium: num(h.premium) });
        }
        if (page.length < 500) break;
        if (latest === null) throw Error('Hyperliquid funding history pagination did not advance');
        cursor = latest + 1;
      }
      return { rows: [...payments.values()].sort((a, b) => a.time - b.time), pages, invalid };
    };
    const [{ rows, pages, invalid }, predicted] = await Promise.all([readHistory(), info({ type: 'predictedFundings' }).catch(() => [])]);
    const missing = rows.slice(1).reduce((n, r, i) => n + Math.max(0, Math.ceil((r.time - rows[i].time) / 3600) - 1), 0);
    const partial = invalid > 0 || missing > 0 || !rows.length || rows[0].time * 1000 - start > 3600_000 || end - rows.at(-1).time * 1000 >= 3600_000;
    const venues = ((predicted || []).find(p => p[0] === c)?.[1] || []).map(([venue, v]) => ({ venue: { HlPerp: 'Hyperliquid', BinPerp: 'Binance', BybitPerp: 'Bybit' }[venue] ?? venue, rate: num(v?.fundingRate), interval_hours: num(v?.fundingIntervalHours), next_funding: num(v?.nextFundingTime) && Math.floor(v.nextFundingTime / 1000) }))
      .filter(v => v.rate !== null && v.interval_hours).map(v => { const annualized = Math.round(v.rate * (8760 / v.interval_hours) * 1e6) / 1e6; return { ...v, rate_pct: pct(v.rate), annualized, annualized_pct: pct(annualized) }; });
    const mean = rows.length ? rows.reduce((n, r) => n + r.rate, 0) / rows.length : null;
    return { kind: 'perp_funding', venue: 'hyperliquid', source: 'Hyperliquid funding history and predicted fundings', symbol: c, observed_at: Math.floor(end / 1000), interval_hours: 1, interval_basis: 'Hyperliquid hourly funding schedule', unit: 'decimal per payment', rate_type: 'realized', current: rows.length ? { ...rows.at(-1), rate_pct: pct(rows.at(-1).rate) } : null,
      mean_hourly: mean, mean_annualized: mean === null ? null : Math.round(mean * 8760 * 1e6) / 1e6, mean_annualized_pct: mean === null ? null : pct(Math.round(mean * 8760 * 1e6) / 1e6), history: rows, predicted: venues,
      coverage: { requested_from: Math.floor(start / 1000), requested_to: Math.floor(end / 1000), first_payment: rows[0]?.time ?? null, last_payment: rows.at(-1)?.time ?? null, payments: rows.length, pages, history_exhausted: true, missing_intervals: missing, invalid_payments: invalid, partial },
      note: 'Hyperliquid pays funding hourly; Binance and Bybit rates are the predicted next payments Hyperliquid publishes, on their own intervals. Annualized = rate x payments per year, no compounding. Rates are decimals; *_pct fields are the same figures in percent. Positive: longs pay shorts. Coverage names actual returned timestamps; gaps or invalid payments make it partial.' };
  }

  /** Open interest in coins and USD at mark, with mark, oracle, premium and 24 h notional volume. */
  async function openInterest({ coin } = {}) {
    const c = checkCoin(coin), dex = c.includes(':') ? c.split(':')[0] : '';
    const [meta, ctxs] = await info({ type: 'metaAndAssetCtxs', ...(dex ? { dex } : {}) });
    const i = (meta?.universe || []).findIndex(u => u.name === c);
    if (i < 0) throw new Error(`Hyperliquid lists no perpetual ${c}`);
    const x = ctxs[i], oi = num(x.openInterest), mark = num(x.markPx);
    return { kind: 'perp_open_interest', venue: 'hyperliquid', source: 'Hyperliquid asset contexts', symbol: c, observed_at: Math.floor(now() / 1000), open_interest: oi, open_interest_usd: oi !== null && mark !== null ? Math.round(oi * mark) : null,
      mark_price: mark, oracle_price: num(x.oraclePx), mid_price: num(x.midPx), premium: num(x.premium), funding: num(x.funding), volume_24h_usd: num(x.dayNtlVlm), prev_day_price: num(x.prevDayPx),
      note: 'Open interest is one side of all open positions, in coins; the USD figure uses the mark price.' };
  }

  /** Every perpetual's context in one call, on the main dex or a HIP-3 builder dex (xyz is trade.xyz): mark, oracle,
   *  prior-day price, funding, OI in USD, 24 h volume and the maximum leverage. */
  async function contexts({ dex = '' } = {}) {
    const d = String(dex || '').toLowerCase();
    if (d && !/^[a-z]{2,10}$/.test(d)) throw new Error('dex must be a HIP-3 dex name such as xyz');
    const [meta, ctxs] = await info({ type: 'metaAndAssetCtxs', ...(d ? { dex: d } : {}) });
    return (meta?.universe || []).map((u, i) => { const x = ctxs?.[i] || {}, mark = num(x.markPx), oi = num(x.openInterest); return { coin: u.name, mark, oracle: num(x.oraclePx), prev_day_price: num(x.prevDayPx), funding_hourly: num(x.funding), premium: num(x.premium), open_interest: oi, open_interest_usd: oi !== null && mark !== null ? oi * mark : null, volume_24h_usd: num(x.dayNtlVlm), max_leverage: num(u.maxLeverage), delisted: !!u.isDelisted }; })
      .filter(r => !r.delisted && r.mark !== null);
  }
  /** The HIP-3 builder dexes deployed on Hyperliquid (name and full name; xyz is trade.xyz). */
  async function dexes() {
    return ((await info({ type: 'perpDexs' })) || []).filter(Boolean).map(x => ({ name: x.name, full_name: x.fullName || x.name }));
  }
  /** Predicted next funding per coin and venue (Hyperliquid, Binance, Bybit), annualized. */
  async function predictedAll() {
    const rows = (await info({ type: 'predictedFundings' })) || [];
    return rows.map(([coin, venues]) => ({ coin, venues: (venues || []).map(([venue, v]) => ({ venue: { HlPerp: 'Hyperliquid', BinPerp: 'Binance', BybitPerp: 'Bybit' }[venue] ?? venue, rate: num(v?.fundingRate), interval_hours: num(v?.fundingIntervalHours) }))
      .filter(v => v.rate !== null && v.interval_hours).map(v => ({ ...v, annualized: v.rate * (8760 / v.interval_hours) })) }));
  }

  /** The top 20 levels a side, as Hyperliquid aggregates them, best first. */
  async function book({ coin } = {}) {
    const c = checkCoin(coin), b = await info({ type: 'l2Book', coin: c });
    const side = list => (list || []).map(l => ({ price: num(l.px), size: num(l.sz), orders: num(l.n) })).filter(l => l.price !== null && l.size !== null);
    const [bids, asks] = [side(b?.levels?.[0]), side(b?.levels?.[1])];
    return { venue: 'hyperliquid', symbol: c, time: Math.floor(Number(b?.time) / 1000) || Math.floor(now() / 1000), bids, asks, mid: bids[0] && asks[0] ? (bids[0].price + asks[0].price) / 2 : null };
  }

  // Held feeds: one WebSocket per coin and channel for this process, kept until stopped or idle for 15 minutes.
  const feeds = new Map();
  function feedKey(c, channel) { return `${c}|${channel}`; }
  function startFeed({ coin, channel = 'trades' } = {}) {
    if (typeof WebSocketImpl !== 'function') throw new Error('This Node has no WebSocket');
    const c = checkCoin(coin);
    if (!['trades', 'l2Book'].includes(channel)) throw new Error('channel must be trades or l2Book');
    const key = feedKey(c, channel);
    if (feeds.has(key)) { feeds.get(key).touched = now(); return readFeed({ coin: c, channel }); }
    const feed = { coin: c, channel, started_at: now(), touched: now(), messages: 0, trades: [], book: null, error: null, socket: new WebSocketImpl(WS) };
    feed.socket.onopen = () => feed.socket.send(JSON.stringify({ method: 'subscribe', subscription: { type: channel, coin: c } }));
    feed.socket.onmessage = event => {
      let m; try { m = JSON.parse(String(event.data)); } catch { return; }
      if (m.channel === 'trades' && Array.isArray(m.data)) { feed.messages += 1; for (const t of m.data) feed.trades.push({ time: Math.floor(Number(t.time) / 1000), side: t.side === 'B' ? 'buy' : 'sell', price: num(t.px), size: num(t.sz) }); if (feed.trades.length > 500) feed.trades.splice(0, feed.trades.length - 500); }
      if (m.channel === 'l2Book' && m.data?.levels) { feed.messages += 1; const [bids, asks] = m.data.levels; feed.book = { time: Math.floor(Number(m.data.time) / 1000), bids: (bids || []).slice(0, 10).map(l => [num(l.px), num(l.sz)]), asks: (asks || []).slice(0, 10).map(l => [num(l.px), num(l.sz)]) }; }
    };
    feed.socket.onerror = () => { feed.error = 'The feed connection failed'; };
    feed.socket.onclose = () => { feed.closed = true; };
    feed.idle = setInterval(() => { if (now() - feed.touched > idleMs) stopFeed({ coin: c, channel }); }, 60_000);
    feed.idle.unref?.();
    feeds.set(key, feed);
    return readFeed({ coin: c, channel });
  }
  function readFeed({ coin, channel = 'trades' } = {}) {
    const c = checkCoin(coin), feed = feeds.get(feedKey(c, channel));
    if (!feed) return { kind: 'live_feed', venue: 'hyperliquid', symbol: c, channel, running: false, note: 'No feed is running for this coin and channel; start one first.' };
    feed.touched = now();
    const t = feed.trades, buy = t.filter(x => x.side === 'buy').reduce((n, x) => n + x.price * x.size, 0), sell = t.filter(x => x.side === 'sell').reduce((n, x) => n + x.price * x.size, 0);
    return { kind: 'live_feed', venue: 'hyperliquid', source: 'Hyperliquid public WebSocket', symbol: c, channel, running: !feed.closed, error: feed.error, started_at: Math.floor(feed.started_at / 1000), observed_at: Math.floor(now() / 1000),
      messages: feed.messages, trades_seen: t.length, buy_notional: Math.round(buy * 100) / 100, sell_notional: Math.round(sell * 100) / 100, last_price: t.at(-1)?.price ?? null, recent: t.slice(-20).reverse(), book: feed.book,
      note: 'Held by this workspace process since started_at; it stops after 15 minutes without a read, or on stop. Counts cover only what arrived while it ran.' };
  }
  function stopFeed({ coin, channel = 'trades' } = {}) {
    const c = checkCoin(coin), key = feedKey(c, channel), feed = feeds.get(key);
    if (!feed) return { kind: 'live_feed', symbol: c, channel, running: false, note: 'No feed was running.' };
    const last = readFeed({ coin: c, channel });
    clearInterval(feed.idle); try { feed.socket.close(); } catch {}
    feeds.delete(key);
    return { ...last, running: false, stopped: true };
  }

  return { trades, funding, openInterest, book, contexts, dexes, predictedAll, feed: { start: startFeed, read: readFeed, stop: stopFeed }, close: () => { for (const f of feeds.values()) { clearInterval(f.idle); try { f.socket.close(); } catch {} } feeds.clear(); } };
}
