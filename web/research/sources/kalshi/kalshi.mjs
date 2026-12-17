// Kalshi public market data (2026-11-08): events, markets, order books and price history from the public REST API,
// with no key or account. Kalshi is a US-regulated event-contract exchange; a contract pays $1 if it resolves Yes, so a
// price in dollars reads as an indicative probability, the same way a Polymarket price does. Prices are quotes and
// trades on Kalshi, not calibrated probabilities, and two venues' contracts on one question can resolve on different
// rules: compare them only as an explicit pair, with both rules shown.
const BASE = 'https://api.elections.kalshi.com/trade-api/v2';
const TICKER = /^[A-Z0-9][A-Z0-9._-]{1,80}$/;
export const KALSHI_INTERVAL_MINUTES = Object.freeze({ '1m': 1, '1h': 60, '1d': 1440 });
const dollars = v => { if (v === null || v === undefined || v === '') return null; const n = Number(v); return Number.isFinite(n) ? n : null; };
const num = dollars;

export function checkTicker(input, what = 'ticker') {
  const t = String(input ?? '').trim().toUpperCase();
  if (!TICKER.test(t)) throw new Error(`${what} must be a Kalshi ticker such as KXFEDDECISION-26DEC-H25`);
  return t;
}

/** One market as the tools return it: prices in dollars (0–1), the rule text, and when it closes. */
export function marketSummary(m) {
  const bid = dollars(m.yes_bid_dollars), ask = dollars(m.yes_ask_dollars);
  return { ticker: m.ticker, event_ticker: m.event_ticker, title: m.title, outcome: m.yes_sub_title || m.subtitle || null, status: m.status,
    yes_bid: bid, yes_ask: ask, midpoint: bid !== null && ask !== null && ask >= bid ? Math.round((bid + ask) / 2 * 10000) / 10000 : null,
    last_price: dollars(m.last_price_dollars), previous_price: dollars(m.previous_price_dollars), volume: num(m.volume_fp), volume_24h: num(m.volume_24h_fp),
    open_interest: num(m.open_interest_fp), close_time: m.close_time || null, result: m.result || null, rules: typeof m.rules_primary === 'string' ? m.rules_primary.slice(0, 600) : null };
}

const tokens = text => String(text).toLowerCase().split(/[^a-z0-9]+/).filter(Boolean);
// A query word matches a whole word, or the start of one when it has four letters or more ("dec" is not "decision").
const matches = (word, toks, code = '') => toks.some(t => t === word || (word.length >= 4 && t.startsWith(word))) || (word.length >= 3 && code.includes(word));

export function createKalshi({ fetchImpl = fetch, now = () => Date.now(), sleep = ms => new Promise(r => setTimeout(r, ms)) } = {}) {
  async function get(path) {
    let response;
    // A 429 is Kalshi's rate limit: wait as asked (or a second) and try again, twice at most.
    for (let attempt = 0; ; attempt += 1) {
      response = await fetchImpl(`${BASE}${path}`, { headers: { accept: 'application/json' }, signal: AbortSignal.timeout(12000) });
      if (response.status !== 429 || attempt >= 2) break;
      const wait = Math.min(Number(response.headers?.get?.('retry-after')) * 1000 || 1000, 5000);
      await sleep(wait);
    }
    if (response.status === 429) throw new Error('Kalshi rate limit reached; try again shortly');
    if (response.status === 404) throw new Error('Kalshi has no such market or event');
    if (!response.ok) throw new Error(`Kalshi returned HTTP ${response.status}`);
    return response.json();
  }
  let seriesList = null;
  // Kalshi has no text search. The series list (about 16,000, cached for an hour) is matched on the query words first,
  // then the open events of the best-matching series; an event matches on its series title plus its own title.
  async function listSeries() {
    if (seriesList && now() - seriesList.at < 3_600_000) return seriesList.series;
    const body = await get('/series');
    seriesList = { at: now(), series: (body.series || []).map(x => ({ ticker: x.ticker, title: String(x.title || ''), category: x.category || '', toks: tokens(`${x.title} ${(x.tags || []).join(' ')}`), code: String(x.ticker || '').toLowerCase().replace(/^kx/, '') })) };
    return seriesList.series;
  }
  const seriesOf = new Map();
  async function seriesFor(ticker) {
    if (seriesOf.has(ticker)) return seriesOf.get(ticker);
    const { market } = await get(`/markets/${encodeURIComponent(ticker)}`);
    const { event } = await get(`/events/${encodeURIComponent(market.event_ticker)}`);
    const info = { series: event.series_ticker, market };
    seriesOf.set(ticker, info);
    return info;
  }

  async function search({ query, limit = 5 } = {}) {
    const q = String(query ?? '').trim();
    if (!q || q.length > 120) throw new Error('query must be 1–120 characters');
    const max = Math.min(Math.max(Number.isInteger(limit) ? limit : 5, 1), 10);
    let events, matchedSeries = [];
    if (/^KX[A-Z0-9-]+$/i.test(q)) {
      // A ticker: an event, or a series' open events.
      const t = q.toUpperCase();
      events = await get(`/events/${encodeURIComponent(t)}`).then(b => [b.event]).catch(() => get(`/events?series_ticker=${encodeURIComponent(t)}&status=open&limit=${max}`).then(b => b.events || []));
    } else {
      const words = [...new Set(tokens(q).filter(w => w.length > 1))];
      if (!words.length) throw new Error('query needs at least one word');
      // Rare words count more: "fed" picks out the Fed series where "decision" matches every central bank.
      const all = await listSeries(), weight = Object.fromEntries(words.map(w => [w, Math.log((all.length + 1) / (1 + all.filter(x => matches(w, x.toks, x.code)).length))]));
      matchedSeries = all.map(x => ({ ...x, score: words.filter(w => matches(w, x.toks, x.code)).reduce((n, w) => n + weight[w], 0) })).filter(x => x.score > 0)
        .sort((a, b) => b.score - a.score || (a.category === 'Sports') - (b.category === 'Sports') || a.title.length - b.title.length).slice(0, 10);
      const candidates = [];
      for (const x of matchedSeries.slice(0, 3)) {
        const body = await get(`/events?series_ticker=${encodeURIComponent(x.ticker)}&status=open&limit=25`);
        for (const e of body.events || []) { const toks = [...x.toks, ...tokens(`${e.title} ${e.sub_title || ''}`)]; candidates.push({ ...e, score: words.filter(w => matches(w, toks, x.code)).length }); }
      }
      const full = candidates.filter(e => e.score === words.length);
      events = (full.length ? full : candidates.filter(e => e.score > 0)).sort((a, b) => b.score - a.score || String(a.strike_date || '').localeCompare(String(b.strike_date || '')));
    }
    const chosen = events.filter(Boolean).slice(0, max);
    const out = [];
    for (const e of chosen) {
      const body = await get(`/markets?event_ticker=${encodeURIComponent(e.event_ticker)}&limit=50`);
      out.push({ event_ticker: e.event_ticker, series_ticker: e.series_ticker, title: e.title, sub_title: e.sub_title || null, mutually_exclusive: e.mutually_exclusive === true,
        markets: (body.markets || []).map(marketSummary).sort((a, b) => (b.volume_24h ?? 0) - (a.volume_24h ?? 0) || Math.abs((a.midpoint ?? a.last_price ?? 0) - 0.5) - Math.abs((b.midpoint ?? b.last_price ?? 0) - 0.5)) });
    }
    return { kind: 'kalshi', source: 'Kalshi public market data', query: q, observed_at: Math.floor(now() / 1000), events: out,
      series: matchedSeries.map(({ ticker, title, category }) => ({ ticker, title, category })),
      note: 'Kalshi prices are dollars per $1 contract: indicative, not calibrated probabilities or guaranteed fills. Read each market\'s rule before comparing it with another venue. If the events miss, search again with a series ticker from series.' };
  }

  async function book({ ticker } = {}) {
    const t = checkTicker(ticker);
    const [{ orderbook_fp: ob }, { market }] = await Promise.all([get(`/markets/${encodeURIComponent(t)}/orderbook`), get(`/markets/${encodeURIComponent(t)}`)]);
    const levels = list => (Array.isArray(list) ? list : []).map(([p, s]) => ({ price: Number(p), size: Number(s) })).filter(l => Number.isFinite(l.price) && Number.isFinite(l.size) && l.size > 0);
    // Kalshi lists resting bids on both sides. A No bid at p is an offer to sell Yes at 1 − p, so Yes asks come from No bids.
    const bids = levels(ob?.yes_dollars).sort((a, b) => b.price - a.price);
    const asks = levels(ob?.no_dollars).map(l => ({ price: Math.round((1 - l.price) * 10000) / 10000, size: l.size })).sort((a, b) => a.price - b.price);
    const bestBid = bids[0]?.price ?? null, bestAsk = asks[0]?.price ?? null;
    return { kind: 'kalshi_book', source: 'Kalshi public order book', ticker: t, title: market?.title || t, outcome: market?.yes_sub_title || null, observed_at: Math.floor(now() / 1000),
      bids: bids.slice(0, 10), asks: asks.slice(0, 10), best_bid: bestBid, best_ask: bestAsk,
      midpoint: bestBid !== null && bestAsk !== null && bestAsk >= bestBid ? Math.round((bestBid + bestAsk) / 2 * 10000) / 10000 : null,
      spread: bestBid !== null && bestAsk !== null ? Math.round((bestAsk - bestBid) * 10000) / 10000 : null,
      rules: market?.rules_primary?.slice(0, 600) || null,
      note: 'Yes asks are derived from resting No bids (1 − price). Sizes are contracts. Displayed liquidity is not a guaranteed fill.' };
  }

  // until (unix seconds) ends the window earlier, for a settled market's last days before its close.
  async function history({ ticker, interval = '1d', days = 90, until } = {}) {
    const t = checkTicker(ticker);
    const minutes = KALSHI_INTERVAL_MINUTES[interval];
    if (!minutes) throw new Error(`interval must be one of ${Object.keys(KALSHI_INTERVAL_MINUTES).join(', ')}`);
    const span = Math.min(Math.max(Number.isInteger(days) ? days : 90, 1), interval === '1m' ? 1 : interval === '1h' ? 41 : 1000) * 86400;
    const { series, market } = await seriesFor(t);
    const end = Math.min(Math.floor(now() / 1000), Number.isFinite(until) ? Math.floor(until) : Infinity), start = end - span;
    const body = await get(`/series/${encodeURIComponent(series)}/markets/${encodeURIComponent(t)}/candlesticks?start_ts=${start}&end_ts=${end}&period_interval=${minutes}`);
    // Each period's price: the last trade when there was one, otherwise the bid/ask midpoint, so quiet periods are not gaps.
    const rows = (body.candlesticks || []).map(c => {
      const trade = dollars(c.price?.close_dollars), bid = dollars(c.yes_bid?.close_dollars), ask = dollars(c.yes_ask?.close_dollars);
      const mid = bid !== null && ask !== null && ask >= bid && ask > 0 ? (bid + ask) / 2 : null;
      return { time: Number(c.end_period_ts), price: trade ?? mid, basis: trade !== null ? 'trade' : mid !== null ? 'midpoint' : null, volume: num(c.volume_fp) };
    }).filter(r => Number.isFinite(r.time) && r.price !== null).sort((a, b) => a.time - b.time);
    const midpoints = rows.filter(r => r.basis === 'midpoint').length;
    return { kind: 'kalshi_history', source: 'Kalshi public candlesticks', ticker: t, title: market.title, outcome: market.yes_sub_title || null, interval, observed_at: end, rows,
      rules: market.rules_primary?.slice(0, 600) || null,
      note: `Close price per ${interval === '1d' ? 'day' : interval === '1m' ? 'minute' : 'hour'}: last trade${midpoints ? `, or the bid/ask midpoint for the ${midpoints} period${midpoints === 1 ? '' : 's'} without a trade` : ''}. Indicative, not a calibrated probability.` };
  }

  /** Open single markets closing within `hours`, most traded first (up to five pages of 1000 scanned). */
  async function closing({ hours = 168, limit = 20 } = {}) {
    const from = Math.floor(now() / 1000), to = from + Math.min(Math.max(hours, 1), 24 * 90) * 3600, markets = [];
    let cursor = '', pages = 0;
    do {
      const body = await get(`/markets?status=open&mve_filter=exclude&min_close_ts=${from}&max_close_ts=${to}&limit=1000${cursor ? `&cursor=${encodeURIComponent(cursor)}` : ''}`);
      markets.push(...(body.markets || []).map(marketSummary));
      cursor = body.cursor || ''; pages += 1;
    } while (cursor && pages < 5);
    markets.sort((a, b) => (b.volume_24h ?? 0) - (a.volume_24h ?? 0));
    return { venue: 'kalshi', scanned: markets.length, complete: !cursor, markets: markets.slice(0, Math.min(Math.max(limit, 1), 100)) };
  }
  /** Settled markets of one series, newest close first, each with its result. */
  async function settled({ series, limit = 40 } = {}) {
    const s = checkTicker(series, 'series');
    const body = await get(`/markets?series_ticker=${encodeURIComponent(s)}&status=settled&limit=${Math.min(Math.max(limit, 1), 200)}`);
    return (body.markets || []).map(marketSummary).filter(m => m.result === 'yes' || m.result === 'no').sort((a, b) => String(b.close_time).localeCompare(String(a.close_time)));
  }

  return { search, book, history, closing, settled };
}
