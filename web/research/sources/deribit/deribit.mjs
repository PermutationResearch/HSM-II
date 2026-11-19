// Deribit options (2026-11-09): the deepest crypto options market, read from its public API (keyless,
// www.deribit.com/api/v2/public). One book-summary call carries every listed option of a currency (mark price in
// the coin, mark IV in percent, the expiry's forward as underlying_price, the index as estimated_delivery_price, open
// interest and 24-hour volume in contracts of one coin); instruments add strikes and expiries; the trade tape carries
// block trades with their legs, combo and IV; DVOL is Deribit's 30-day implied volatility index. These are the inputs
// for what options analytics sites such as greeks.live show (open interest by strike, max pain, block flow, term
// structure, skew); the analytics themselves live with the desk's options tools. Prices are converted to USD at the
// index, as Deribit's inverse options are quoted in the coin.
const API = 'https://www.deribit.com/api/v2/public';
export const DERIBIT_CURRENCIES = Object.freeze({ BTC: 'BTC', ETH: 'ETH' });

export function currencyOf(value = 'BTC') {
  const c = String(value).toUpperCase().replace(/USD$/, '').trim();
  if (!DERIBIT_CURRENCIES[c]) throw new Error('currency must be BTC or ETH');
  return c;
}

export function createDeribit({ fetchImpl = fetch, now = () => Date.now(), sleep = ms => new Promise(r => setTimeout(r, ms)), gapMs = 60, api = API } = {}) {
  let chain = Promise.resolve(), last = 0;
  const cache = new Map();
  function get(method, params = {}) {
    const run = async () => {
      const wait = last + gapMs - now();
      if (wait > 0) await sleep(wait);
      last = now();
      const qs = new URLSearchParams(Object.entries(params).filter(([, v]) => v !== undefined).map(([k, v]) => [k, String(v)])).toString();
      const response = await fetchImpl(`${api}/${method}?${qs}`, { headers: { accept: 'application/json' }, signal: AbortSignal.timeout(20000) });
      const body = await response.json().catch(() => null);
      if (response.status === 429) throw new Error('Deribit is rate limiting this client; try again shortly');
      if (!response.ok || body?.error) throw new Error(`Deribit: ${String(body?.error?.message || `HTTP ${response.status}`).slice(0, 160)}`);
      return body.result;
    };
    const p = chain.then(run, run);
    chain = p.catch(() => {});
    return p;
  }
  async function cached(key, ms, load) {
    const hit = cache.get(key);
    if (hit && now() - hit.at < ms) return hit.value;
    const value = await load();
    cache.set(key, { at: now(), value });
    return value;
  }

  /** Every listed option of a currency, merged from instruments and the book summary, prices in USD. */
  async function options(currency) {
    const c = currencyOf(currency);
    const [instruments, summary] = await Promise.all([cached(`instruments:${c}`, 300000, () => get('get_instruments', { currency: c, kind: 'option', expired: false })), get('get_book_summary_by_currency', { currency: c, kind: 'option' })]);
    const byName = new Map(instruments.map(i => [i.instrument_name, i]));
    return summary.map(s => {
      const i = byName.get(s.instrument_name);
      if (!i) return null;
      const index = s.estimated_delivery_price, usd = v => (Number.isFinite(v) ? v * index : null);
      return { name: s.instrument_name, type: i.option_type, strike: i.strike, expiration: Math.floor(i.expiration_timestamp / 1000), expiry_date: new Date(i.expiration_timestamp).toISOString().slice(0, 10),
        mark: usd(s.mark_price), mark_coin: s.mark_price, iv: Number.isFinite(s.mark_iv) ? s.mark_iv / 100 : null, forward: s.underlying_price, index, bid: usd(s.bid_price), ask: usd(s.ask_price),
        open_interest: s.open_interest ?? null, volume: s.volume ?? null, volume_usd: s.volume_usd ?? null };
    }).filter(Boolean);
  }

  /** Option trades over the last `hours`, newest first, paged backwards by time (1000 a page, `maxPages` at most). */
  async function trades(currency, { hours = 24, maxPages = 12 } = {}) {
    const c = currencyOf(currency), end = now(), start = end - Math.min(Math.max(hours, 0.1), 72) * 3600000, out = [];
    let cursor = end, complete = false;
    for (let page = 0; page < maxPages; page++) {
      const r = await get('get_last_trades_by_currency_and_time', { currency: c, kind: 'option', start_timestamp: Math.floor(start), end_timestamp: Math.floor(cursor), count: 1000, sorting: 'desc' });
      out.push(...r.trades);
      if (!r.has_more || !r.trades.length) { complete = true; break; }
      // The next page ends at the oldest timestamp seen, inclusive: a block's legs share a timestamp and may straddle the
      // page boundary. Overlap is dropped by trade id; a full page of one millisecond steps back one to keep moving.
      const oldest = r.trades.at(-1).timestamp;
      cursor = oldest < cursor ? oldest : oldest - 1;
    }
    const seen = new Set();
    return { trades: out.filter(t => (seen.has(t.trade_id) ? false : seen.add(t.trade_id))), complete, start: Math.floor(start / 1000), end: Math.floor(end / 1000) };
  }

  /** Deribit's DVOL index, daily OHLC, over the last `days`. */
  async function dvol(currency, { days = 365 } = {}) {
    const c = currencyOf(currency), end = now(), start = end - Math.min(Math.max(days, 2), 1500) * 86400000, rows = [];
    let cursor = end;
    for (let page = 0; page < 6; page++) {
      const r = await get('get_volatility_index_data', { currency: c, start_timestamp: Math.floor(start), end_timestamp: Math.floor(cursor), resolution: '1D' });
      rows.unshift(...r.data);
      if (!r.continuation || r.continuation <= start) break;
      cursor = r.continuation;
    }
    const seen = new Set();
    return rows.filter(r => (seen.has(r[0]) ? false : seen.add(r[0]))).sort((a, b) => a[0] - b[0]).map(([t, open, high, low, close]) => ({ time: Math.floor(t / 1000), open, high, low, close }));
  }
  /**
   * Daily closes of one instrument, live or expired (Deribit keeps an expired future's bars under its name), as
   * { time: UTC day start in seconds, close }, oldest first, for `from`..`to` in seconds or the last `days` days. The
   * UTC day still running is left out. An instrument Deribit does not know gives no rows.
   */
  async function dailyCloses({ instrument, from, to, days } = {}) {
    if (!/^[A-Z]{3,5}-(PERPETUAL|\d{1,2}[A-Z]{3}\d{2})$/.test(String(instrument))) throw new Error('instrument must be a perpetual or dated future such as BTC-PERPETUAL or BTC-27DEC24');
    const clock = Math.floor(now() / 1000);
    if (Number.isFinite(days)) { to = clock; from = clock - Math.min(Math.max(Math.floor(days), 1), 5000) * 86400; }
    if (!Number.isFinite(from) || !Number.isFinite(to) || to <= from) throw new Error('from and to are times in seconds, in order');
    const got = await get('get_tradingview_chart_data', { instrument_name: instrument, resolution: '1D', start_timestamp: Math.floor(from * 1000), end_timestamp: Math.floor(to * 1000) }).catch(error => { if (/not.?found|invalid|no such|instrument/i.test(error.message)) return null; throw error; });
    const rows = got?.status === 'ok' ? got.ticks.map((t, i) => ({ time: Math.floor(t / 86_400_000) * 86400, close: got.close[i] })).filter(x => Number.isFinite(x.close) && x.close > 0 && x.time + 86400 <= clock) : [];
    return { kind: 'daily_closes', source: 'Deribit public chart data', instrument, rows };
  }
  return { get, options, trades, dvol, dailyCloses };
}
