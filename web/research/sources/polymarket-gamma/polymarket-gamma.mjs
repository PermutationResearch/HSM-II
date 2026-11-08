// Polymarket Gamma public API (2026-11-08): open events ending within a window, most traded first, no key. Each event
// keeps its markets' outcome prices and CLOB token ids so a book or history can be read next.
const BASE = 'https://gamma-api.polymarket.com';
const num = v => { const n = Number(v); return Number.isFinite(n) ? n : null; };
const parse = v => { try { return typeof v === 'string' ? JSON.parse(v) : Array.isArray(v) ? v : []; } catch { return []; } };

export function gammaMarket(m) {
  const outcomes = parse(m.outcomes), prices = parse(m.outcomePrices), tokens = parse(m.clobTokenIds);
  return { question: m.question, slug: m.slug, end_date: m.endDate || null, volume_24h: num(m.volume24hr), liquidity: num(m.liquidityNum ?? m.liquidity), best_bid: num(m.bestBid), best_ask: num(m.bestAsk),
    outcomes: outcomes.map((o, i) => ({ outcome: o, price: num(prices[i]), token_id: tokens[i] ?? null })), rules: typeof m.description === 'string' ? m.description.slice(0, 600) : null };
}

export function createPolymarketGamma({ fetchImpl = fetch, now = () => Date.now() } = {}) {
  async function closing({ hours = 168, limit = 20 } = {}) {
    const to = new Date(now() + Math.min(Math.max(hours, 1), 24 * 90) * 3600_000).toISOString(), from = new Date(now()).toISOString();
    const response = await fetchImpl(`${BASE}/events?closed=false&end_date_min=${from}&end_date_max=${to}&order=volume24hr&ascending=false&limit=${Math.min(Math.max(limit, 1), 100)}`, { headers: { accept: 'application/json' }, signal: AbortSignal.timeout(12000) });
    if (!response.ok) throw new Error(`Polymarket Gamma returned HTTP ${response.status}`);
    const events = await response.json();
    return { venue: 'polymarket', events: (Array.isArray(events) ? events : []).map(e => ({ title: e.title, slug: e.slug, end_date: e.endDate || null, volume_24h: num(e.volume24hr), markets: (e.markets || []).filter(m => !m.closed).map(gammaMarket).sort((a, b) => (b.volume_24h ?? 0) - (a.volume_24h ?? 0)) })) };
  }
  /** Open events by 24 h volume, each with all its open markets (for pairing with another venue). */
  async function top({ limit = 20 } = {}) {
    const response = await fetchImpl(`${BASE}/events?closed=false&active=true&order=volume24hr&ascending=false&limit=${Math.min(Math.max(limit, 1), 50)}`, { headers: { accept: 'application/json' }, signal: AbortSignal.timeout(12000) });
    if (!response.ok) throw new Error(`Polymarket Gamma returned HTTP ${response.status}`);
    const events = await response.json();
    return (Array.isArray(events) ? events : []).map(e => ({ title: e.title, slug: e.slug, end_date: e.endDate || null, volume_24h: num(e.volume24hr), markets: (e.markets || []).filter(m => !m.closed).map(gammaMarket) }));
  }
  return { closing, top };
}
