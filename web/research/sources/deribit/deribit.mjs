// Deribit options (2026-11-09): the deepest crypto options market, read from its public API (keyless,
// www.deribit.com/api/v2/public). One book-summary call carries every listed option of a currency (mark price in
// the coin, mark IV in percent, the expiry's forward as underlying_price, the index as estimated_delivery_price, open
// interest and 24-hour volume in contracts of one coin); instruments add strikes and expiries; the trade tape carries
// block trades with their legs, combo and IV; DVOL is Deribit's 30-day implied volatility index. These are the inputs
// for what options analytics sites such as greeks.live show (open interest by strike, max pain, block flow, term
// structure, skew); the analytics themselves live with the desk's options tools. Prices are converted to USD at the
// index, as Deribit's inverse options are quoted in the coin.
const API = 'https://www.deribit.com/api/v2/public', HISTORY = 'https://history.deribit.com/api/v2/public';
const YEAR = 365.25 * 86400, MONTHS = { JAN: 0, FEB: 1, MAR: 2, APR: 3, MAY: 4, JUN: 5, JUL: 6, AUG: 7, SEP: 8, OCT: 9, NOV: 10, DEC: 11 };
// The standard normal distribution function (Abramowitz and Stegun 26.2.17). A source imports no other module, so it is written here.
const cdf = x => { const k = 1 / (1 + 0.2316419 * Math.abs(x)), p = 0.3989422804014327 * Math.exp(-x * x / 2) * k * (0.319381530 + k * (-0.356563782 + k * (1.781477937 + k * (-1.821255978 + k * 1.330274429)))); return x >= 0 ? 1 - p : p; };
export const SKEW_DELTAS = Object.freeze([5, 10, 15, 20, 25, 35]);

/**
 * One option trade as a point on its expiry's smile: the Black-76 delta its own implied volatility gives at the index
 * price and time of the trade (the index stands in for the expiry's forward). Null when the trade cannot be placed.
 */
export function tradePoint(trade) {
  const m = /^[A-Z]+-(\d{1,2})([A-Z]{3})(\d{2})-(\d+)-([CP])$/.exec(trade?.instrument_name ?? '');
  if (!m || !(m[2] in MONTHS)) return null;
  const expiry = Date.UTC(2000 + Number(m[3]), MONTHS[m[2]], Number(m[1]), 8) / 1000, strike = Number(m[4]), time = trade.timestamp / 1000, t = (expiry - time) / YEAR, sigma = trade.iv / 100, f = trade.index_price;
  if (!(t > 0) || !(sigma > 0) || !(f > 0) || !(strike > 0)) return null;
  const d1 = (Math.log(f / strike) + sigma * sigma * t / 2) / (sigma * Math.sqrt(t));
  return { expiry, strike, type: m[5], time, iv: trade.iv, delta: m[5] === 'C' ? cdf(d1) : cdf(d1) - 1 };
}

/**
 * Call and put implied volatility at fixed deltas and one tenor, from a set of option trades as of `at` (seconds):
 * the latest trade of each contract places it on its expiry's smile; the smile is read at each delta between the
 * traded contracts on either side of it (never beyond them); the tenor is read between the expiries on either side
 * of it in total variance, or from one expiry within half to twice the tenor. Skew is call minus put, in volatility
 * points. A delta with no trades around it is left out.
 */
export function skewFromTrades(trades, { at, tenorDays = 30, deltas = SKEW_DELTAS } = {}) {
  const latest = new Map();
  for (const trade of trades) { const p = tradePoint(trade); if (!p || p.time > at) continue; const key = `${p.expiry}|${p.type}|${p.strike}`, seen = latest.get(key); if (!seen || p.time > seen.time) latest.set(key, p); }
  const smiles = new Map();
  for (const p of latest.values()) { const days = (p.expiry - at) / 86400; if (days < 2) continue; const s = smiles.get(p.expiry) ?? smiles.set(p.expiry, { days, C: [], P: [] }).get(p.expiry); s[p.type].push({ x: Math.abs(p.delta) * 100, iv: p.iv }); }
  const onSmile = (points, x) => { let below = null, above = null; for (const p of points) { if (p.x <= x && (!below || p.x > below.x)) below = p; if (p.x >= x && (!above || p.x < above.x)) above = p; }
    return !below || !above ? null : above.x === below.x ? (below.iv + above.iv) / 2 : below.iv + (above.iv - below.iv) * (x - below.x) / (above.x - below.x); };
  const atTenor = (type, x) => { let near = null, far = null;
    for (const s of smiles.values()) { const iv = onSmile(s[type], x); if (iv === null) continue; if (s.days <= tenorDays && (!near || s.days > near.days)) near = { days: s.days, iv }; if (s.days > tenorDays && (!far || s.days < far.days)) far = { days: s.days, iv }; }
    if (near && far) return Math.sqrt((near.iv ** 2 * near.days + (far.iv ** 2 * far.days - near.iv ** 2 * near.days) * (tenorDays - near.days) / (far.days - near.days)) / tenorDays);
    const one = [near, far].filter(s => s && s.days >= tenorDays / 2 && s.days <= tenorDays * 2).sort((a, b) => Math.abs(a.days - tenorDays) - Math.abs(b.days - tenorDays))[0];
    return one ? one.iv : null; };
  const out = {};
  for (const delta of deltas) { const call = atTenor('C', delta), put = atTenor('P', delta); if (call !== null && put !== null) out[delta] = { call_iv: Math.round(call * 1e4) / 1e4, put_iv: Math.round(put * 1e4) / 1e4, skew: Math.round((call - put) * 1e4) / 1e4 }; }
  return out;
}
export const DERIBIT_CURRENCIES = Object.freeze({ BTC: 'BTC', ETH: 'ETH' });

export function currencyOf(value = 'BTC') {
  const c = String(value).toUpperCase().replace(/USD$/, '').trim();
  if (!DERIBIT_CURRENCIES[c]) throw new Error('currency must be BTC or ETH');
  return c;
}

export function createDeribit({ fetchImpl = fetch, now = () => Date.now(), sleep = ms => new Promise(r => setTimeout(r, ms)), gapMs = 60, api = API } = {}) {
  let chain = Promise.resolve(), last = 0;
  const cache = new Map();
  function get(method, params = {}, base = api) {
    const run = async () => {
      const wait = last + gapMs - now();
      if (wait > 0) await sleep(wait);
      last = now();
      const qs = new URLSearchParams(Object.entries(params).filter(([, v]) => v !== undefined).map(([k, v]) => [k, String(v)])).toString();
      const response = await fetchImpl(`${base}/${method}?${qs}`, { headers: { accept: 'application/json' }, signal: AbortSignal.timeout(20000) });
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
   * { time: the bar's opening time in seconds, close }, oldest first, for `from`..`to` in seconds or the last `days`
   * days. Deribit's daily bars open at 08:00 UTC (measured 2026-11-19), so a bar's close is known 24 hours after
   * `time`, not at midnight; a bar that has not closed is left out. An instrument Deribit does not know gives no rows.
   */
  async function dailyCloses({ instrument, from, to, days } = {}) {
    if (!/^[A-Z]{3,5}-(PERPETUAL|\d{1,2}[A-Z]{3}\d{2})$/.test(String(instrument))) throw new Error('instrument must be a perpetual or dated future such as BTC-PERPETUAL or BTC-27DEC24');
    const clock = Math.floor(now() / 1000);
    if (Number.isFinite(days)) { to = clock; from = clock - Math.min(Math.max(Math.floor(days), 1), 5000) * 86400; }
    if (!Number.isFinite(from) || !Number.isFinite(to) || to <= from) throw new Error('from and to are times in seconds, in order');
    const got = await get('get_tradingview_chart_data', { instrument_name: instrument, resolution: '1D', start_timestamp: Math.floor(from * 1000), end_timestamp: Math.floor(to * 1000) }).catch(error => { if (/not.?found|invalid|no such|instrument/i.test(error.message)) return null; throw error; });
    const rows = got?.status === 'ok' ? got.ticks.map((t, i) => ({ time: Math.floor(t / 1000), close: got.close[i] })).filter(x => Number.isFinite(x.close) && x.close > 0 && x.time + 86400 <= clock) : [];
    return { kind: 'daily_closes', source: 'Deribit public chart data', instrument, rows };
  }
  // A UTC day's skew is worked out once per process: a study of several deltas, or several backfills, share the reads.
  const skewDays = new Map();
  /** The last option trades of one UTC day (up to 2,000, newest first), from the history host and then the live one for recent days. */
  async function closingTrades(coin, day) {
    for (const base of [HISTORY, api]) {
      const out = []; let end = (day + 86400) * 1000 - 1;
      for (let page = 0; page < 2; page += 1) {
        const got = await get('get_last_trades_by_currency_and_time', { currency: coin, kind: 'option', start_timestamp: day * 1000, end_timestamp: end, count: 1000, sorting: 'desc' }, base);
        const list = got?.trades ?? []; out.push(...list);
        // A busy day's last thousand trades span minutes; a second page is read only while the first covers under three hours.
        if (!got?.has_more || !list.length || (day + 86400) * 1000 - list.at(-1).timestamp >= 3 * 3_600_000) break;
        end = list.at(-1).timestamp - 1;
      }
      if (out.length) return out;
    }
    return [];
  }
  /**
   * Daily call-minus-put skew at fixed deltas and a 30-day tenor, rebuilt from the day's closing option trades, for
   * the last `days` complete UTC days, oldest first. About one request a day not already worked out, so a caller
   * that is not prepared to wait sets `limit` and is refused a longer read.
   */
  async function optionSkew({ currency = 'BTC', days = 30, limit = null } = {}) {
    const coin = currencyOf(currency), today = Math.floor(now() / 86_400_000) * 86400, span = Math.min(Math.max(Math.floor(days), 1), 3650), wanted = Array.from({ length: span }, (_, i) => today - (span - i) * 86400);
    const missing = wanted.filter(day => !skewDays.has(`${coin}|${day}`)).length;
    if (limit !== null && missing > limit) throw new Error(`rebuilding ${missing} days of skew takes about one request a day; at most ${limit} are read without a backfill`);
    const rows = [];
    for (const day of wanted) {
      const key = `${coin}|${day}`;
      if (!skewDays.has(key)) skewDays.set(key, closingTrades(coin, day).then(list => ({ trades: list.length, skew: skewFromTrades(list, { at: day + 86400 }) })).catch(error => { skewDays.delete(key); throw error; }));
      const got = await skewDays.get(key);
      if (Object.keys(got.skew).length) rows.push({ time: day, trades: got.trades, skew: got.skew });
    }
    return { kind: 'option_skew_history', source: 'Deribit public option trades, rebuilt here', currency: coin, tenor_days: 30, observed_at: Math.floor(now() / 1000), rows };
  }
  return { get, options, trades, dvol, dailyCloses, optionSkew };
}

// Single-call reads behind get_deribit_options, get_deribit_option_ticker and get_deribit_dvol: a bounded option book
// summary, one instrument's ticker with provider Greeks, and 24 hours of hourly DVOL. Prices are indicative and option prices are in the instrument's quoted units.
export function createDeribitOptions({ fetchImpl = fetch, now = () => Date.now() } = {}) {
  async function read(method, params) {
    const url = new URL(`https://www.deribit.com/api/v2/public/${method}`);
    for (const [key, value] of Object.entries(params)) url.searchParams.set(key, String(value));
    const response = await fetchImpl(url, { signal: AbortSignal.timeout(8000) });
    if (!response.ok) throw new Error(`Deribit returned HTTP ${response.status}`);
    const body = await response.json();
    if (body.error || body.result == null) throw new Error(`Deribit ${body.error?.message || 'returned no data'}`);
    return body.result;
  }
  function currency(value) {
    if (!['BTC', 'ETH'].includes(value)) throw new Error('Currency must be BTC or ETH');
    return value;
  }
  return {
    async chain({ currency: asset, limit = 100 }) {
      currency(asset);
      if (!Number.isInteger(limit) || limit < 1 || limit > 500) throw new Error('Limit must be 1–500');
      const rows = await read('get_book_summary_by_currency', { currency: asset, kind: 'option' });
      if (!Array.isArray(rows)) throw new Error('Invalid Deribit option chain');
      return { source: 'Deribit public option book summaries', observed_at: Math.floor(now() / 1000), currency: asset, total: rows.length, truncated: rows.length > limit, rows: rows.slice(0, limit), note: 'Indicative snapshots, not guaranteed executable prices; option prices use the instrument quote currency and mark IV is percent.' };
    },
    async ticker({ instrument_name }) {
      if (typeof instrument_name !== 'string' || !/^(BTC|ETH)-[A-Z0-9.-]{3,60}$/.test(instrument_name)) throw new Error('Provide a BTC or ETH Deribit instrument name');
      const quote = await read('ticker', { instrument_name });
      return { source: 'Deribit public ticker', observed_at: Math.floor(now() / 1000), quote, note: 'Provider Greeks and implied volatility are estimates; a reported zero is a value, not missing data. Quotes are not guaranteed fills.' };
    },
    async dvol({ currency: asset }) {
      currency(asset); const end = now();
      const result = await read('get_volatility_index_data', { currency: asset, start_timestamp: end - 86400000, end_timestamp: end, resolution: '3600' });
      if (!Array.isArray(result.data)) throw new Error('Invalid Deribit volatility index response');
      return { source: 'Deribit public volatility index', currency: asset, observed_at: Math.floor(end / 1000), rows: result.data, note: 'Rows are provider timestamp, open, high, low, close; the latest interval may be incomplete.' };
    },
  };
}
