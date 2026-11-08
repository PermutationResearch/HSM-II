// Binance spot public market data (2026-11-08): klines and the best bid and ask, no key. Binance refuses some regions
// (HTTP 451); the error says so rather than pretending the market is empty.
const BASE = 'https://api.binance.com/api/v3';
const SYMBOL = /^[A-Z0-9]{2,12}(USDT|USDC|FDUSD|BTC|ETH|EUR|JPY)$/;
const INTERVALS = new Set(['1m', '5m', '15m', '1h', '4h', '1d', '1w']);
const SECONDS = { '1m': 60, '5m': 300, '15m': 900, '1h': 3600, '4h': 14400, '1d': 86400, '1w': 604800 };
const num = v => { const n = Number(v); return Number.isFinite(n) ? n : null; };

export function binanceSymbol(input) {
  const raw = String(input ?? '').trim().toUpperCase().replace(/[-/_]/g, '');
  const s = /^[A-Z0-9]{2,8}$/.test(raw) && !SYMBOL.test(raw) ? `${raw}USDT` : raw;
  if (!SYMBOL.test(s)) throw new Error('symbol must look like BTC or BTCUSDT');
  return s;
}

export function createBinance({ fetchImpl = fetch, now = () => Date.now() } = {}) {
  async function get(path) {
    const response = await fetchImpl(`${BASE}${path}`, { headers: { accept: 'application/json' }, signal: AbortSignal.timeout(10000) });
    if (response.status === 451) throw new Error('Binance refuses requests from this region (HTTP 451)');
    if (!response.ok) throw new Error(`Binance returned HTTP ${response.status}`);
    return response.json();
  }
  async function klines({ symbol = 'BTCUSDT', interval = '1d', days = 90 } = {}) {
    const s = binanceSymbol(symbol);
    if (!INTERVALS.has(interval)) throw new Error(`interval must be one of ${[...INTERVALS].join(', ')}`);
    const end = now(), start = end - Math.min(Math.max(days, 1), 3650) * 86400_000, want = Math.min(Math.ceil((end - start) / 1000 / SECONDS[interval]), 3000), rows = [];
    let from = start;
    while (rows.length < want) {
      const batch = await get(`/klines?symbol=${s}&interval=${interval}&startTime=${from}&limit=1000`);
      if (!Array.isArray(batch) || !batch.length) break;
      for (const k of batch) rows.push({ time: Math.floor(k[0] / 1000), open: num(k[1]), high: num(k[2]), low: num(k[3]), close: num(k[4]), volume: num(k[5]) });
      from = batch.at(-1)[0] + 1;
      if (batch.length < 1000) break;
    }
    return { kind: 'price_series', source: 'Binance spot public klines', venue: 'binance', symbol: s, interval, observed_at: Math.floor(now() / 1000), rows: rows.slice(-want),
      note: 'Binance spot trade candles; the newest candle may still be open.' };
  }
  async function bookTicker({ symbol = 'BTCUSDT' } = {}) {
    const s = binanceSymbol(symbol), t = await get(`/ticker/bookTicker?symbol=${s}`);
    const bid = num(t.bidPrice), ask = num(t.askPrice);
    return { venue: 'binance', symbol: s, bid, ask, price: bid !== null && ask !== null ? (bid + ask) / 2 : null, time: Math.floor(now() / 1000) };
  }
  return { klines, bookTicker };
}
