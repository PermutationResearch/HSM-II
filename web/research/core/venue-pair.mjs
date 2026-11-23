// Prediction-market venue pair (2026-11-08): one Polymarket outcome and one Kalshi market, compared only because the
// agent or the person paired them. Two venues' contracts on the same question can resolve on different rules, sources
// or deadlines, so both rule texts travel with the numbers and the gap is a quote difference, not an arbitrage claim.
// Both prices are dollars per $1 Yes contract; the gap is in percentage points of that dollar.
const GAMMA = 'https://gamma-api.polymarket.com/markets', FIND = ' Find ids with search_polymarket and search_kalshi, or a pair with divergence_scan.';
import { round } from './lifecycle.mjs';
const parseList = v => { if (Array.isArray(v)) return v; try { const x = JSON.parse(v); return Array.isArray(x) ? x : []; } catch { return []; } };

export function createVenuePair({ kalshi, polymarketBook, polymarketHistory, fetchImpl = fetch, now = () => Date.now() }) {
  // The Polymarket market behind an outcome token: its question, which outcome the token is, its rules and end date.
  async function polymarketMarket(tokenId) {
    const response = await fetchImpl(`${GAMMA}?clob_token_ids=${encodeURIComponent(tokenId)}`, { headers: { accept: 'application/json' }, signal: AbortSignal.timeout(10000) });
    if (!response.ok) throw new Error(`Polymarket market lookup returned HTTP ${response.status}`);
    const market = (await response.json())?.[0];
    if (!market) throw new Error('Polymarket has no market for that outcome token');
    const tokens = parseList(market.clobTokenIds), outcomes = parseList(market.outcomes), index = tokens.indexOf(tokenId);
    return { question: market.question, outcome: outcomes[index] ?? null, rules: typeof market.description === 'string' ? market.description.slice(0, 600) : null, end_date: market.endDate || null };
  }

  async function compare({ polymarket_token_id: token, kalshi_ticker: ticker, days = 90 } = {}) {
    if (typeof token !== 'string' || !/^[0-9]{1,78}$/.test(token)) throw new Error(`polymarket_token_id must be a numeric outcome token id.${FIND}`);
    const span = Math.min(Math.max(Number.isInteger(days) ? days : 90, 2), 365);
    const [pmMarket, pmBook, kBook, pmHistory, kHistory] = await Promise.all([
      polymarketMarket(token), polymarketBook({ token_id: token }), kalshi.book({ ticker }),
      // Polymarket's hourly history rejects 3m and 1y; max returns what it keeps (about four weeks), so the pair's history is that long at most.
      polymarketHistory({ token_id: token, interval: span <= 31 ? '1m' : 'max' }).catch(() => null),
      kalshi.history({ ticker, interval: '1d', days: span }).catch(() => null),
    ]).catch(e => { throw new Error(`${e?.message || e}.${FIND}`); });
    const venue = (name, market, outcome, b, rules, observedAt) => ({ venue: name, market, outcome, bid: b.best_bid ?? null, ask: b.best_ask ?? null, midpoint: b.midpoint ?? null,
      spread: Number.isFinite(b.best_bid) && Number.isFinite(b.best_ask) ? round(b.best_ask - b.best_bid) : null, rules, observed_at: observedAt });
    const pm = venue('Polymarket', pmMarket.question, pmMarket.outcome, pmBook, pmMarket.rules, pmBook.observed_at ?? null);
    const k = venue('Kalshi', kBook.title, kBook.outcome, kBook, kBook.rules, kBook.observed_at ?? null);
    // Daily history: each Kalshi daily close (its period ends at the exchange's day boundary) against the latest
    // Polymarket price at or before that same moment, so both numbers describe the same instant.
    const pmRows = (pmHistory?.rows || []).filter(r => Number.isFinite(r.time) && Number.isFinite(r.price)).sort((a, b) => a.time - b.time);
    const history = [];
    let cursor = -1;
    for (const r of kHistory?.rows || []) {
      while (cursor + 1 < pmRows.length && pmRows[cursor + 1].time <= r.time) cursor += 1;
      const p = pmRows[cursor];
      // A Polymarket price older than a day is not the same moment; skip that day rather than carry it forward.
      if (p && r.time - p.time <= 86400) history.push({ at: r.time, label: new Date((r.time - 1) * 1000).toLocaleDateString('en-CA', { timeZone: 'America/New_York' }), polymarket: p.price, kalshi: r.price });
    }
    const gap = Number.isFinite(pm.midpoint) && Number.isFinite(k.midpoint) ? round((k.midpoint - pm.midpoint) * 100, 2) : null;
    return { kind: 'venue_pair', source: 'Polymarket CLOB and Kalshi public data', observed_at: Math.floor(now() / 1000), venues: [pm, k], gap_pp: gap, history: history.slice(-span),
      polymarket_token_id: token, kalshi_ticker: kBook.ticker,
      note: 'An explicit pair: the two contracts may resolve on different rules, sources or deadlines, so read both rules. Prices are dollars per $1 Yes contract; the gap is Kalshi minus Polymarket midpoint in percentage points, a quote difference before fees, not an arbitrage.' };
  }

  return { compare, polymarketMarket };
}
