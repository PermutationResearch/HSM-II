// Yahoo Finance chart endpoint (2026-11-08): daily or hourly bars for stocks, ETFs and indexes, no key. It is an
// unofficial public endpoint, for personal research; Yahoo can change or refuse it without notice.
const BASE = 'https://query1.finance.yahoo.com/v8/finance/chart';
const SYMBOL = /^[A-Z0-9^][A-Z0-9.=^-]{0,14}$/;
const RANGES = { '1h': ['1h', '730d'], '1d': ['1d', '10y'], '1wk': ['1wk', 'max'] };
const num = v => (Number.isFinite(v) ? v : null);

export function equitySymbol(input) {
  const s = String(input ?? '').trim().toUpperCase();
  if (!SYMBOL.test(s)) throw new Error('symbol must be a ticker such as AAPL, SPY or ^GSPC');
  return s;
}

export function createYahooChart({ fetchImpl = fetch, now = () => Date.now() } = {}) {
  const cache=new Map(),pending=new Map();
  async function search({ query, limit = 8 } = {}) {
    const text = String(query || '').trim();
    if (text.length < 2 || text.length > 120) throw Error('Search needs 2–120 characters');
    const count = Math.min(12, Math.max(1, Number(limit) || 8));
    const url = new URL('https://query1.finance.yahoo.com/v1/finance/search');
    url.searchParams.set('q', text); url.searchParams.set('quotesCount', String(count)); url.searchParams.set('newsCount', '0');
    const response = await fetchImpl(url, { headers: { accept: 'application/json', 'user-agent': 'Mozilla/5.0 research-desk' }, signal: AbortSignal.timeout(12000) });
    if (!response.ok) throw Error(`Yahoo symbol search returned HTTP ${response.status}`);
    const body = await response.json();
    return { source: 'Yahoo Finance symbol search (unofficial public endpoint)', observed_at: Math.floor(now() / 1000),
      instruments: (body.quotes || []).filter(quote => typeof quote.symbol === 'string' && SYMBOL.test(quote.symbol.toUpperCase())).slice(0, count)
        .map(quote => ({ symbol: quote.symbol.toUpperCase(), name: quote.longname || quote.shortname || quote.symbol,
          exchange: quote.exchDisp || quote.exchange || null, instrument_type: quote.quoteType || quote.typeDisp || null })) };
  }
  async function fetchChart({ symbol, interval = '1d', days = 365 } = {}) {
    const s = equitySymbol(symbol), [iv] = RANGES[interval] || [];
    if (!iv) throw new Error(`interval must be one of ${Object.keys(RANGES).join(', ')}`);
    const end = Math.floor(now() / 1000), start = end - Math.min(Math.max(days, 1), interval === '1h' ? 729 : 3650) * 86400;
    const response = await fetchImpl(`${BASE}/${encodeURIComponent(s)}?period1=${start}&period2=${end}&interval=${iv}&includePrePost=false`, { headers: { accept: 'application/json', 'user-agent': 'Mozilla/5.0 research-desk' }, signal: AbortSignal.timeout(12000) });
    if (!response.ok) throw new Error(`Yahoo returned HTTP ${response.status} for ${s}`);
    const body = await response.json(), result = body.chart?.result?.[0];
    if (!result) throw new Error(body.chart?.error?.description || `Yahoo has no chart for ${s}`);
    const q = result.indicators?.quote?.[0] || {}, adj = result.indicators?.adjclose?.[0]?.adjclose;
    const rows = (result.timestamp || []).map((t, i) => ({ time: t, open: num(q.open?.[i]), high: num(q.high?.[i]), low: num(q.low?.[i]), close: num(q.close?.[i]), adj_close: num(adj?.[i]), volume: num(q.volume?.[i]) })).filter(r => r.close !== null);
    const m = result.meta || {};
    return { kind: 'price_series', source: 'Yahoo Finance chart (unofficial public endpoint)', venue: 'yahoo', symbol: s, name: m.longName || m.shortName || null, currency: m.currency || null, exchange: m.fullExchangeName || m.exchangeName || null, interval, observed_at: Math.floor(now() / 1000),
      last_price: num(m.regularMarketPrice), last_time: num(m.regularMarketTime), rows,
      note: 'Exchange-session bars from Yahoo; close is split-adjusted, adj_close also includes dividends. Unofficial endpoint; not exchange data you can redistribute.' };
  }
  async function chart({symbol,interval='1d',days=365}={}){
    const s=equitySymbol(symbol);if(!RANGES[interval])throw Error('Unsupported Yahoo interval');
    if(!Number.isFinite(days)||days<1)throw Error('days must be positive');
    const args={symbol:s,interval,days:Math.min(Math.ceil(days),interval==='1h'?729:3650)},key=JSON.stringify(args),hit=cache.get(key);
    if(hit && now()<hit.expires)return {...structuredClone(hit.value),cache:{hit:true,ttl_ms:15000}};
    if(pending.has(key))return structuredClone(await pending.get(key));
    const work=fetchChart(args).then(value=>{if(cache.size>=64)cache.delete(cache.keys().next().value);cache.set(key,{value,expires:now()+15000});return {...value,cache:{hit:false,ttl_ms:15000}}});
    pending.set(key,work);try{return structuredClone(await work)}finally{pending.delete(key)}
  }
  return { chart, search };
}
