// Pre-send context uses the desk's existing price readers. It never calls a model,
// changes a conversation, or invents the event/consensus fields absent from them.
import { createYahooChart } from '../../research/sources/yahoo-chart/yahoo-chart.mjs';
import { guessKind } from '../../research/series/series-desk.mjs';

const SYMBOL = /^[A-Z][A-Z0-9.-]{0,14}$/;
const finite = Number.isFinite;
const day = time => new Date(time * 1000).toISOString().slice(0, 10);
const MISSING = ['Latest company event is not available from the connected price reader.',
  'Upcoming report and analyst consensus are not available from the connected price reader.',
  'Investor presentation slides are not available from the connected price reader.'];

export function composerSymbols(value) {
  if (typeof value !== 'string' || !value.trim()) throw Error('Choose one to four ticker symbols');
  const symbols = [...new Set(value.split(',').map(symbol => symbol.trim().toUpperCase()))];
  if (symbols.length > 4 || symbols.some(symbol => !SYMBOL.test(symbol))) throw Error('Choose one to four valid ticker symbols');
  return symbols;
}

function emptyCompany(symbol, reason) {
  return { symbol, name: symbol, status: 'unavailable', price: null, latest_event: null,
    upcoming_event: null, chart: null, slide: null, missing: [reason, ...MISSING] };
}

function priceContext(symbol, payload, evidenceId, kind) {
  const rows = (payload.rows || []).filter(row => finite(row.time) && row.time > 0 && finite(row.close) && row.close > 0)
    .sort((a, b) => a.time - b.time);
  const latest = rows.at(-1);
  const live = finite(payload.last_price) && payload.last_price > 0 && finite(payload.last_time) && payload.last_time > 0
    && (!latest || payload.last_time >= latest.time);
  const value = live ? payload.last_price : latest?.close;
  const at = live ? payload.last_time : latest?.time;
  const prior = rows.findLast(row => kind === 'equity' ? day(row.time) < day(at) : row.time < at);
  const source = payload.source || payload.venue || 'Desk price reader';
  const quote = kind === 'crypto' ? /-?(USDT|USDC|USD)$/.exec(payload.symbol || '')?.[1] : null;
  const currency = payload.currency || quote || null;
  const missing = [...MISSING];
  if (!finite(value)) missing.unshift('Price is unavailable: the reader returned no positive price with a timestamp.');
  if (!prior) missing.push('Price change is unavailable: no previous daily close is present.');
  return {
    symbol, name: payload.name || symbol, status: finite(value) ? 'partial' : 'unavailable',
    price: finite(value) ? { value, currency, at, label: live ? 'Latest market price' : 'Latest daily candle close',
      change_pct: prior ? (value / prior.close - 1) * 100 : null,
      change_label: kind === 'equity' ? 'vs previous session close' : 'vs previous daily candle close',
      change_from: prior?.time ?? null, change_to: at, source, evidence_id: evidenceId } : null,
    latest_event: null, upcoming_event: null,
    chart: rows.length >= 2 ? { title: 'Price history · last 30 days', unit: currency,
      rows: rows.map(row => ({ time: row.time, value: row.close })), source, evidence_id: evidenceId } : null,
    slide: null, missing,
  };
}

export function createComposerContext({ equityReader = createYahooChart().chart, seriesReader, evidenceStore,
  now = () => Date.now(), ttlMs = 60_000 } = {}) {
  const cache = new Map(), pending = new Map();

  async function read(symbol) {
    const saved = cache.get(symbol);
    if (saved && now() - saved.saved_at < ttlMs) return saved;
    if (pending.has(symbol)) return pending.get(symbol);
    const work = (async () => {
      const kind = guessKind(symbol) === 'crypto' ? 'crypto' : 'equity';
      const args = kind === 'equity' ? { symbol, interval: '1d', days: 30 } : { asset: symbol, kind, interval: '1d', days: 30 };
      let company;
      try {
        if (kind === 'crypto' && !seriesReader) throw Error('Crypto reader is unavailable');
        const payload = await (kind === 'equity' ? equityReader(args) : seriesReader(args));
        const returnedSymbol = String(payload?.symbol || '').toUpperCase();
        if (returnedSymbol !== symbol && !(kind === 'crypto' && new RegExp(`^${symbol}-?(USD|USDT|USDC)$`).test(returnedSymbol))) {
          throw Error('Price reader returned another instrument');
        }
        const evidenceId = evidenceStore.put({ tool: kind === 'equity' ? 'yahoo_chart' : 'get_series', args, payload });
        if (!evidenceId) throw Error('Price evidence could not be retained');
        company = priceContext(symbol, payload, evidenceId, kind);
      } catch {
        company = emptyCompany(symbol, 'Price data is unavailable from the connected reader.');
      }
      const result = { company, observed_at: Math.floor(now() / 1000), saved_at: now() };
      cache.set(symbol, result);
      return result;
    })();
    pending.set(symbol, work);
    try { return await work; } finally { pending.delete(symbol); }
  }

  async function context(symbols) {
    const wanted = composerSymbols(symbols);
    const results = await Promise.all(wanted.map(read));
    return { observed_at: Math.min(...results.map(result => result.observed_at)), companies: results.map(result => result.company) };
  }
  return { context };
}
