// Prediction-market scans (2026-11-08), built on readers passed in (no source imports): what resolves soon on each
// venue, candidate cross-venue pairs with their gap, the cost of filling a size on one book, and a calibration study of
// a Kalshi series from its settled markets. Pairs found by title are candidates only: two venues can word the same
// question differently or resolve it on different rules, so a pair is confirmed only after both rules are read
// (compare_prediction_venues).
// Filler and words every market title shares ("winner", a year) carry no identity: "Mississippi Senate winner 2026"
// and "Worlds 2026: Winner" matched on them in the first live scan (2026-11-08).
const STOP = new Set(['the', 'will', 'and', 'for', 'with', 'from', 'that', 'this', 'what', 'who', 'when', 'win', 'wins', 'winner', 'winners', 'yes', 'are', 'after', 'before', 'meeting', 'market', 'price', 'above', 'below', 'between', 'there', 'next', 'end']);
const words = text => new Set(String(text ?? '').toLowerCase().replace(/(\d),(\d)/g, '$1$2').split(/[^a-z0-9.]+/).filter(w => w.length >= 3 && !STOP.has(w) && !/^20\d\d$/.test(w)));
const numbers = text => new Set([...String(text ?? '').replace(/(\d),(\d)/g, '$1$2').matchAll(/\d+(?:\.\d+)?/g)].map(m => String(Number(m[0]))));
export function similarity(a, b) {
  const x = words(a), y = words(b);
  if (!x.size || !y.size) return 0;
  const shared = [...x].filter(w => y.has(w)).length;
  return shared / (x.size + y.size - shared);
}
const sameNumbers = (a, b) => { const x = numbers(a), y = numbers(b); return !x.size || !y.size || [...x].some(n => y.has(n)); };
const round = (v, d = 4) => (Number.isFinite(v) ? Math.round(v * 10 ** d) / 10 ** d : null);
const levelsOf = list => (Array.isArray(list) ? list : []).map(l => Array.isArray(l) ? { price: Number(l[0]), size: Number(l[1]) } : { price: Number(l.price), size: Number(l.size) }).filter(l => Number.isFinite(l.price) && Number.isFinite(l.size) && l.size > 0);

/** Walk one side of a book for `contracts`: filled amount, average and worst price, cost, and what the shown depth could not fill. */
export function walkBook(levels, contracts) {
  let left = contracts, cost = 0, worst = null;
  for (const l of levels) { if (left <= 0) break; const take = Math.min(left, l.size); cost += take * l.price; left -= take; worst = l.price; }
  const filled = contracts - left;
  return { filled: round(filled, 2), unfilled: round(left, 2), average_price: filled ? round(cost / filled) : null, worst_price: worst, cost: round(cost, 2) };
}

export function createPredictionScan({ kalshi, polymarketGamma, kalshiRanking, polymarketBook, now = () => Date.now() }) {
  async function resolutionCalendar({ hours = 168, venue = 'both', limit = 15 } = {}) {
    const [k, p] = await Promise.allSettled([venue === 'polymarket' ? null : kalshi.closing({ hours, limit }), venue === 'kalshi' ? null : polymarketGamma.closing({ hours, limit })]);
    const err = r => (r.status === 'rejected' ? String(r.reason?.message || r.reason).slice(0, 160) : null);
    return { kind: 'resolution_calendar', source: 'Kalshi and Polymarket public APIs', observed_at: Math.floor(now() / 1000), hours,
      kalshi: k.value ? { scanned: k.value.scanned, complete: k.value.complete, markets: k.value.markets.map(m => ({ ticker: m.ticker, title: m.title, outcome: m.outcome, close_time: m.close_time, midpoint: m.midpoint ?? m.last_price, volume_24h: m.volume_24h })) } : null,
      polymarket: p.value ? { events: p.value.events.map(e => ({ title: e.title, end_date: e.end_date, volume_24h: e.volume_24h, lead: e.markets[0] ? { question: e.markets[0].question, price: e.markets[0].outcomes[0]?.price, token_id: e.markets[0].outcomes[0]?.token_id } : null })) } : null,
      errors: [['kalshi', err(k)], ['polymarket', err(p)]].filter(([, e]) => e).map(([venue, error]) => ({ venue, error })),
      note: 'Close and end times as each venue states them; a market can close early, and its rule decides when it resolves. Kalshi volume is contracts, Polymarket USD.' };
  }

  /** Candidate pairs among each venue's most traded events, with outcome-level gaps where the outcomes line up. */
  async function divergenceScan({ limit = 20, min_similarity = 0.34, min_gap_pp = 0 } = {}) {
    const [poly, kal] = await Promise.all([polymarketGamma.top({ limit }), kalshiRanking.top({ limit: 25 })]);
    const pairs = [];
    for (const k of kal.events) {
      const best = poly.map(p => ({ p, s: similarity(`${k.title} ${k.sub_title ?? ''}`, p.title) })).filter(x => x.s >= min_similarity && sameNumbers(k.title, x.p.title)).sort((a, b) => b.s - a.s)[0];
      if (best) pairs.push({ kalshi: k, polymarket: best.p, similarity: round(best.s, 2) });
    }
    const out = [];
    for (const pair of pairs.slice(0, 8)) {
      if (out.length >= 6) break;
      const markets = (await kalshi.search({ query: pair.kalshi.event_ticker, limit: 1 }).catch(() => ({ events: [] }))).events[0]?.markets || [];
      const outcomes = [];
      for (const km of markets.slice(0, 12)) {
        const label = `${km.title} ${km.outcome ?? ''}`;
        const match = pair.polymarket.markets.map(pm => ({ pm, s: similarity(label, pm.question) })).filter(x => x.s >= 0.25 && sameNumbers(label, x.pm.question)).sort((a, b) => b.s - a.s)[0];
        if (!match) continue;
        const yes = match.pm.outcomes.find(o => /^yes$/i.test(o.outcome)) ?? match.pm.outcomes[0], kp = km.midpoint ?? km.last_price;
        const gap = Number.isFinite(kp) && Number.isFinite(yes?.price) ? round((kp - yes.price) * 100, 1) : null;
        outcomes.push({ kalshi_ticker: km.ticker, kalshi_outcome: km.outcome, kalshi_price: kp, polymarket_question: match.pm.question, polymarket_token_id: yes?.token_id ?? null, polymarket_price: yes?.price ?? null, gap_pp: gap, match: round(match.s, 2) });
      }
      const shown = outcomes.filter(o => o.gap_pp === null || Math.abs(o.gap_pp) >= min_gap_pp).sort((a, b) => Math.abs(b.gap_pp ?? 0) - Math.abs(a.gap_pp ?? 0));
      // Titles alike but no outcome in common: not the same question.
      if (!outcomes.length) continue;
      out.push({ kalshi_event: pair.kalshi.event_ticker, kalshi_title: pair.kalshi.title, polymarket_title: pair.polymarket.title, polymarket_slug: pair.polymarket.slug, title_similarity: pair.similarity, outcomes: shown.slice(0, 6), rules_read: false });
    }
    return { kind: 'divergence_scan', source: 'Polymarket Gamma and Kalshi public data', observed_at: Math.floor(now() / 1000), scanned: { polymarket_events: poly.length, kalshi_events: kal.events.length }, pairs: out,
      note: 'Pairs are matched on titles and outcome wording among the most traded events only; none is confirmed. Read both rules with compare_prediction_venues before treating a gap as the same question priced twice. Gap = Kalshi minus Polymarket, in percentage points.' };
  }

  async function liquidityCheck({ venue, ticker, token_id, contracts = 100 } = {}) {
    const size = Math.min(Math.max(Number(contracts) || 100, 1), 1_000_000);
    const book = venue === 'polymarket' ? await polymarketBook({ token_id }) : await kalshi.book({ ticker });
    const bids = levelsOf(book.bids).sort((a, b) => b.price - a.price), asks = levelsOf(book.asks).sort((a, b) => a.price - b.price);
    const mid = bids[0] && asks[0] ? (bids[0].price + asks[0].price) / 2 : null;
    const depth = cents => ({ bids: round(bids.filter(l => mid !== null && l.price >= mid - cents / 100).reduce((n, l) => n + l.size, 0), 2), asks: round(asks.filter(l => mid !== null && l.price <= mid + cents / 100).reduce((n, l) => n + l.size, 0), 2) });
    const buy = walkBook(asks, size), sell = walkBook(bids, size);
    return { kind: 'liquidity_check', venue: venue === 'polymarket' ? 'polymarket' : 'kalshi', market: book.title || book.market || ticker || token_id, ticker: ticker ?? null, token_id: token_id ?? null, observed_at: Math.floor(now() / 1000), contracts: size,
      best_bid: bids[0]?.price ?? null, best_ask: asks[0]?.price ?? null, midpoint: round(mid), spread: bids[0] && asks[0] ? round(asks[0].price - bids[0].price) : null, depth_1c: depth(1), depth_5c: depth(5),
      buy_yes: { ...buy, slippage_vs_mid: mid !== null && buy.average_price !== null ? round(buy.average_price - mid) : null }, sell_yes: { ...sell, slippage_vs_mid: mid !== null && sell.average_price !== null ? round(mid - sell.average_price) : null },
      levels_seen: { bids: bids.length, asks: asks.length },
      note: `Walks only the displayed levels (${venue === 'polymarket' ? 'Polymarket shows five a side' : 'ten a side from Kalshi'}); deeper liquidity, hidden orders and fees are not counted. Not a guaranteed fill.` };
  }

  /** Settled markets of a Kalshi series: their price `days_before` close against how they resolved. */
  async function kalshiCalibration({ series, days_before = 1, threshold = 0.5, limit = 30 } = {}) {
    const lead = Math.min(Math.max(Number(days_before) || 1, 1), 60), settled = (await kalshi.settled({ series, limit: Math.min(Math.max(limit, 5), 60) })).slice(0, limit), samples = [];
    for (let i = 0; i < settled.length; i += 4) {
      const batch = await Promise.all(settled.slice(i, i + 4).map(async m => {
        const close = Math.floor(Date.parse(m.close_time) / 1000);
        if (!Number.isFinite(close)) return null;
        const h = await kalshi.history({ ticker: m.ticker, interval: '1d', days: lead + 5, until: close }).catch(() => null);
        const row = h?.rows?.filter(r => r.time <= close - lead * 86400).at(-1);
        return row ? { ticker: m.ticker, outcome: m.outcome, close_time: m.close_time, price: row.price, basis: row.basis, priced_at: row.time, result: m.result } : null;
      }));
      samples.push(...batch.filter(Boolean));
    }
    const yes = s => (s.result === 'yes' ? 1 : 0), brier = samples.length ? samples.reduce((n, s) => n + (s.price - yes(s)) ** 2, 0) / samples.length : null;
    const buckets = [[0, 0.2], [0.2, 0.4], [0.4, 0.6], [0.6, 0.8], [0.8, 1.01]].map(([lo, hi]) => { const inB = samples.filter(s => s.price >= lo && s.price < hi); return { range: `${Math.round(lo * 100)}–${Math.min(100, Math.round(hi * 100))}¢`, markets: inB.length, mean_price: inB.length ? round(inB.reduce((n, s) => n + s.price, 0) / inB.length) : null, resolved_yes: inB.length ? round(inB.reduce((n, s) => n + yes(s), 0) / inB.length) : null }; });
    const over = samples.filter(s => s.price >= threshold);
    return { kind: 'kalshi_calibration', source: 'Kalshi settled markets and candlesticks', series: String(series).toUpperCase(), observed_at: Math.floor(now() / 1000), days_before: lead, threshold, markets_read: settled.length, samples: samples.length,
      brier: round(brier), base_rate_yes: samples.length ? round(samples.reduce((n, s) => n + yes(s), 0) / samples.length) : null, buckets,
      threshold_rule: { markets: over.length, resolved_yes: over.length ? round(over.reduce((n, s) => n + yes(s), 0) / over.length) : null, mean_price: over.length ? round(over.reduce((n, s) => n + s.price, 0) / over.length) : null },
      rows: samples, thin: samples.length < 30,
      note: `Each settled market's last daily price at least ${lead} day(s) before its close (a trade, or the midpoint on quiet days), against its result. Markets of one series share events, so samples are not independent; under 30 samples is thin. Not a backtest of fills.` };
  }

  return { resolutionCalendar, divergenceScan, liquidityCheck, kalshiCalibration };
}
