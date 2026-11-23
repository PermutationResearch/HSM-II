// Most-traded prediction markets (2026-11-08): the top events by 24-hour volume on Polymarket and on Kalshi.
//
// Polymarket ranks its own events by 24-hour volume in one public call (USD). Kalshi has no ranking: its public list
// holds about 190,000 open markets (parlay combos excluded) across some 190 pages, about 45 seconds with its rate
// limit. So the Kalshi ranking is built in the background, kept for 15 minutes, and a stale one (up to two hours) is
// served with its age while a fresh scan runs. Kalshi volume is contracts traded, not dollars; the two lists rank
// within their own venue and are never compared as one unit.
const GAMMA_EVENTS = 'https://gamma-api.polymarket.com/events';
const KALSHI = 'https://api.elections.kalshi.com/trade-api/v2';
const finite = Number.isFinite;
const num = v => { const n = Number(v); return finite(n) ? n : null; };
const parseList = v => { if (Array.isArray(v)) return v; try { const x = JSON.parse(v); return Array.isArray(x) ? x : []; } catch { return []; } };

export async function polymarketTop({ limit = 10, fetchImpl = fetch, now = () => Date.now() } = {}) {
  const n = Math.min(Math.max(Number.isInteger(limit) ? limit : 10, 1), 25);
  const response = await fetchImpl(`${GAMMA_EVENTS}?closed=false&active=true&order=volume24hr&ascending=false&limit=${n}`, { headers: { accept: 'application/json' }, signal: AbortSignal.timeout(10000) });
  if (!response.ok) throw new Error(`Polymarket events returned HTTP ${response.status}`);
  const events = (await response.json()) || [];
  return { venue: 'polymarket', unit: 'USD traded in 24 h', observed_at: Math.floor(now() / 1000),
    events: events.slice(0, n).map((e, i) => {
      // The event's most-traded market, and its Yes price.
      const markets = (e.markets || []).filter(m => !m.closed);
      const lead = markets.reduce((best, m) => ((num(m.volume24hr) ?? 0) > (num(best?.volume24hr) ?? -1) ? m : best), null);
      const prices = parseList(lead?.outcomePrices).map(Number), outcomes = parseList(lead?.outcomes), tokens = parseList(lead?.clobTokenIds);
      return { rank: i + 1, title: e.title, volume_24h: num(e.volume24hr), liquidity: num(e.liquidity), end_date: e.endDate || null, markets: markets.length,
        lead: lead ? { question: lead.question, outcome: outcomes[0] ?? 'Yes', price: finite(prices[0]) ? prices[0] : null, token_id: tokens[0] ?? null,
        end_date: lead.endDate || null, volume_24h: num(lead.volume24hr), liquidity: num(lead.liquidity) } : null };
    }) };
}

export function createKalshiRanking({ fetchImpl = fetch, now = () => Date.now(), sleep = ms => new Promise(r => setTimeout(r, ms)), freshMs = 15 * 60_000, staleMs = 2 * 3_600_000, maxPages = 400 } = {}) {
  let cache = null, scanning = null;
  async function get(path) {
    for (let attempt = 0; ; attempt += 1) {
      const response = await fetchImpl(`${KALSHI}${path}`, { headers: { accept: 'application/json' }, signal: AbortSignal.timeout(15000) });
      if (response.status === 429 && attempt < 5) { await sleep(1000 * (attempt + 1)); continue; }
      if (!response.ok) throw new Error(`Kalshi returned HTTP ${response.status}`);
      return response.json();
    }
  }
  async function scan() {
    const started = now(), byEvent = new Map();
    let cursor = '', pages = 0, markets = 0;
    do {
      const body = await get(`/markets?status=open&mve_filter=exclude&limit=1000${cursor ? `&cursor=${encodeURIComponent(cursor)}` : ''}`);
      for (const m of body.markets || []) {
        markets += 1;
        const v = num(m.volume_24h_fp) ?? 0;
        if (v <= 0) continue;
        const e = byEvent.get(m.event_ticker) || { event_ticker: m.event_ticker, volume_24h: 0, markets: 0, lead: null };
        e.volume_24h += v; e.markets += 1;
        if (!e.lead || v > e.lead.volume_24h) e.lead = { ticker: m.ticker, title: m.title, outcome: m.yes_sub_title || null, volume_24h: v, yes_bid: num(m.yes_bid_dollars), yes_ask: num(m.yes_ask_dollars), last_price: num(m.last_price_dollars), open_interest: num(m.open_interest_fp), liquidity_usd: num(m.liquidity_dollars), close_time: m.close_time || null };
        byEvent.set(m.event_ticker, e);
      }
      cursor = body.cursor || ''; pages += 1;
    } while (cursor && pages < maxPages);
    const ranked = [...byEvent.values()].sort((a, b) => b.volume_24h - a.volume_24h).slice(0, 25);
    // Event titles for the leaders (a market's title can be one outcome's question).
    for (const e of ranked) { try { const { event } = await get(`/events/${encodeURIComponent(e.event_ticker)}`); e.title = event?.title || e.lead?.title; e.sub_title = event?.sub_title || null; } catch { e.title = e.lead?.title; } }
    cache = { events: ranked, scanned_markets: markets, pages, complete: !cursor, scanned_at: Math.floor(started / 1000), took_ms: now() - started };
    return cache;
  }
  const refresh = () => (scanning ??= scan().finally(() => { scanning = null; }));

  /** The ranking: fresh from cache, or stale (with its age) while a new scan runs, or the first scan awaited. */
  async function top({ limit = 10 } = {}) {
    const n = Math.min(Math.max(Number.isInteger(limit) ? limit : 10, 1), 25), age = cache ? now() - cache.scanned_at * 1000 : Infinity;
    if (age > freshMs) { const pending = refresh(); if (!cache || age > staleMs) await pending; else pending.catch(() => {}); }
    const c = cache;
    return { venue: 'kalshi', unit: 'contracts traded in 24 h', observed_at: c.scanned_at, age_seconds: Math.max(0, Math.round((now() - c.scanned_at * 1000) / 1000)), scanned_markets: c.scanned_markets, complete: c.complete,
      events: c.events.slice(0, n).map((e, i) => ({ rank: i + 1, event_ticker: e.event_ticker, title: e.title, sub_title: e.sub_title ?? null, volume_24h: e.volume_24h, markets: e.markets, lead: e.lead })) };
  }
  return { top, warm: () => refresh().catch(() => {}) };
}

// Neither venue holds up the other (brief §14, 2026-11-08). Each list gets venueDeadlineMs; a venue that has not answered
// by then is left out and named in `partial` with the reason, while its read carries on and warms its cache for the next
// request. Polymarket's list is reused for two minutes and served up to 15 minutes old, with its age, while a fresh one
// loads; Kalshi's ranking has its own background scan above.
export function createTopMarkets({ fetchImpl = fetch, now = () => Date.now(), kalshiRanking = createKalshiRanking({ fetchImpl, now }), venueDeadlineMs = 8_000, polymarketFreshMs = 120_000, polymarketStaleMs = 15 * 60_000 } = {}) {
  const lists = new Map();
  function polymarket(limit) {
    const c = lists.get(limit), age = c ? now() - c.at : Infinity, aged = () => ({ ...c.value, age_seconds: Math.round(age / 1000) });
    if (age <= polymarketFreshMs) return Promise.resolve(aged());
    const load = c?.loading ?? polymarketTop({ limit, fetchImpl, now }).then(value => { lists.set(limit, { at: now(), value }); return value; }).finally(() => { if (lists.get(limit)?.loading === load) delete lists.get(limit).loading; });
    if (c) { c.loading = load; if (age <= polymarketStaleMs) { load.catch(() => {}); return Promise.resolve(aged()); } }
    return load;
  }
  const within = (promise, name) => { let timer; return Promise.race([promise, new Promise((_, reject) => { timer = setTimeout(() => reject(new Error(`${name} did not answer within ${venueDeadlineMs / 1000} s; its list is still loading, so ask again shortly`)), venueDeadlineMs); timer.unref?.(); })]).finally(() => clearTimeout(timer)); };
  return async function topMarkets({ venue = 'both', limit = 10 } = {}) {
    if (!['both', 'polymarket', 'kalshi'].includes(venue)) throw new Error('venue must be both, polymarket or kalshi');
    const asked = venue === 'both' ? ['polymarket', 'kalshi'] : [venue];
    const settled = await Promise.allSettled(asked.map(v => (v === 'polymarket' ? within(polymarket(limit), 'Polymarket') : within(kalshiRanking.top({ limit }), 'Kalshi'))));
    const byVenue = Object.fromEntries(asked.map((v, i) => [v, settled[i].status === 'fulfilled' ? settled[i].value : null]));
    const partial = asked.flatMap((v, i) => (settled[i].status === 'rejected' ? [{ venue: v, reason: String(settled[i].reason?.message ?? settled[i].reason).slice(0, 200) }] : []));
    if (partial.length === asked.length) throw new Error(partial.map(p => p.reason).join('; '));
    return { kind: 'prediction_top', observed_at: Math.floor(now() / 1000), polymarket: byVenue.polymarket ?? null, kalshi: byVenue.kalshi ?? null, ...(partial.length ? { partial } : {}),
      note: 'Each list ranks events by 24-hour volume within its own venue: Polymarket in USD, Kalshi in contracts (each pays $1 if Yes). Kalshi\'s ranking comes from a scan of its open markets, refreshed at most every 15 minutes; its age is shown. Prices are indicative, not calibrated probabilities. Liquidity: Polymarket\'s is the event\'s USD liquidity; Kalshi gives the leading market\'s open interest in contracts and its USD liquidity when published.' };
  };
}
