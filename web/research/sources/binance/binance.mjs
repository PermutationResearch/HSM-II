// Binance spot public market data (2026-11-08): klines, order-flow bars with the exact taker split, the price at a
// past minute, the most traded pairs, and the best bid and ask; no key. Binance refuses some regions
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
  // Order-flow bars: Binance reports each kline's taker-buy base and quote volume, so the taker split is exact per bar
  // (the same fields Pinechart's core uses for history): vbuy/vsell in base units, pv the traded quote value, quoteDelta
  // taker buy minus sell in quote, count the trades. Only closed bars unless include_open.
  async function flowBars({ symbol = 'BTCUSDT', interval = '5m', limit = 100, include_open = false } = {}) {
    const s = binanceSymbol(symbol);
    if (!INTERVALS.has(interval)) throw new Error(`interval must be one of ${[...INTERVALS].join(', ')}`);
    const n = Math.min(Math.max(Math.round(limit) || 100, 2), 1000), batch = await get(`/klines?symbol=${s}&interval=${interval}&limit=${n + 1}`), t = now();
    const bars = (Array.isArray(batch) ? batch : []).map(k => { const volume = num(k[5]), buy = num(k[9]), quote = num(k[7]), buyQuote = num(k[10]);
      return { time: Math.floor(k[0] / 1000), open: num(k[1]), high: num(k[2]), low: num(k[3]), close: num(k[4]), vbuy: buy, vsell: volume !== null && buy !== null ? volume - buy : null, pv: quote, quoteDelta: quote !== null && buyQuote !== null ? 2 * buyQuote - quote : null, count: num(k[8]), closed: k[6] < t }; });
    return { venue: 'binance', symbol: s, interval, bars: (include_open ? bars : bars.filter(b => b.closed)).slice(-n) };
  }
  // The close of the one-minute candle holding `at` (seconds), once that minute has closed; null before then.
  async function priceAt({ symbol, at }) {
    const s = binanceSymbol(symbol), start = Math.floor(at / 60) * 60_000;
    if (start + 60_000 > now()) return null;
    const [k] = await get(`/klines?symbol=${s}&interval=1m&startTime=${start}&limit=1`);
    return k && k[0] === start ? num(k[4]) : null;
  }
  // The most traded pairs against one quote asset over 24 hours, without stablecoin and leveraged-token bases.
  async function universe({ quote = 'USDT', limit = 250 } = {}) {
    const rows = await get('/ticker/24hr'), skip = /^(USDC|FDUSD|TUSD|DAI|USDP|BUSD|EUR|EURI|USDE|PYUSD|XUSD|USD1|AEUR|GBP|TRY|BRL)$|(UP|DOWN|BULL|BEAR)$/;
    return rows.filter(r => SYMBOL.test(r.symbol) && r.symbol.endsWith(quote) && !skip.test(r.symbol.slice(0, -quote.length)) && Number(r.count) > 0)
      .map(r => ({ symbol: r.symbol, quote_volume: num(r.quoteVolume), last: num(r.lastPrice) })).sort((a, b) => b.quote_volume - a.quote_volume).slice(0, Math.min(Math.max(limit, 1), 500));
  }
  async function bookTicker({ symbol = 'BTCUSDT' } = {}) {
    const s = binanceSymbol(symbol), t = await get(`/ticker/bookTicker?symbol=${s}`);
    const bid = num(t.bidPrice), ask = num(t.askPrice);
    return { venue: 'binance', symbol: s, bid, ask, price: bid !== null && ask !== null ? (bid + ask) / 2 : null, time: Math.floor(now() / 1000) };
  }
  return { klines, flowBars, priceAt, universe, bookTicker };
}
