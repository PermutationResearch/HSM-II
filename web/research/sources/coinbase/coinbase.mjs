// Coinbase Exchange public market data (2026-11-08): spot candles and the current ticker, no key. Candles come at
// most 300 per request, newest first, as [time, low, high, open, close, volume]; this pages backwards and returns
// them oldest first.
const BASE = 'https://api.exchange.coinbase.com';
const PRODUCT = /^[A-Z0-9]{2,10}-[A-Z]{3,5}$/;
const GRANULARITY = { '1m': 60, '5m': 300, '15m': 900, '1h': 3600, '6h': 21600, '1d': 86400 };
const num = v => { const n = Number(v); return Number.isFinite(n) ? n : null; };

export function coinbaseProduct(input) {
  const raw = String(input ?? '').trim().toUpperCase().replace('/', '-');
  const p = /^[A-Z0-9]{2,10}$/.test(raw) ? `${raw}-USD` : raw;
  if (!PRODUCT.test(p)) throw new Error('product must look like BTC or BTC-USD');
  return p;
}

export function createCoinbase({ fetchImpl = fetch, now = () => Date.now() } = {}) {
  async function get(path) {
    const response = await fetchImpl(`${BASE}${path}`, { headers: { accept: 'application/json', 'user-agent': 'research-desk' }, signal: AbortSignal.timeout(10000) });
    if (!response.ok) throw new Error(`Coinbase returned HTTP ${response.status}`);
    return response.json();
  }
  /** Up to 2000 candles of one product, oldest first. */
  async function candles({ product = 'BTC-USD', interval = '1d', days = 90, maxBars = 2000 } = {}) {
    const p = coinbaseProduct(product), g = GRANULARITY[interval];
    if (!Number.isInteger(maxBars) || maxBars < 1 || maxBars > 2200) throw new Error('maxBars must be an integer from 1 to 2200');
    if (!g) throw new Error(`interval must be one of ${Object.keys(GRANULARITY).join(', ')}`);
    const end = Math.floor(now() / 1000), start = end - Math.min(Math.max(days, 1), 3650) * 86400, want = Math.min(Math.ceil((end - start) / g), maxBars), rows = new Map();
    let to = end;
    while (rows.size < want && to > start) {
      const from = Math.max(start, to - 300 * g), batch = await get(`/products/${p}/candles?granularity=${g}&start=${new Date(from * 1000).toISOString()}&end=${new Date(to * 1000).toISOString()}`);
      if (!Array.isArray(batch) || !batch.length) break;
      for (const [time, low, high, open, close, volume] of batch) if (time >= start) rows.set(time, { time, open: num(open), high: num(high), low: num(low), close: num(close), volume: num(volume) });
      to = from;
    }
    const out = [...rows.values()].sort((a, b) => a.time - b.time).slice(-want);
    return { kind: 'price_series', source: 'Coinbase Exchange public candles', venue: 'coinbase', symbol: p, interval, observed_at: Math.floor(now() / 1000), rows: out,
      note: 'Coinbase spot trade candles in the quote currency; the newest candle may still be open.' };
  }
  async function ticker({ product = 'BTC-USD' } = {}) {
    const p = coinbaseProduct(product), t = await get(`/products/${p}/ticker`);
    return { venue: 'coinbase', symbol: p, price: num(t.price), bid: num(t.bid), ask: num(t.ask), time: Math.floor(Date.parse(t.time) / 1000) || Math.floor(now() / 1000) };
  }
  return { candles, ticker };
}
