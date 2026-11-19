// Thalex crypto options and futures (2026-11-09): the public API (thalex.com/api/v2/public, keyless, CORS open) and the
// live options feed. One WebSocket message on lwt_options.<UL>.all.1000ms carries every listed option of an underlying
// ([mark time, mark, index, forward, iv, [bid, size], [ask, size], last]), so chain-wide cards cost one connection
// instead of a ticker per option; Thalex asks clients not to poll /ticker. REST calls go one at a time at least 260 ms
// apart, because Cloudflare answers 429 (error 1015) near 5 requests a second; a 429 waits for Retry-After, twice at
// most. The pricing is Black-76 on each expiry's forward with zero rates and a 365.25-day year, as Thalex's own tools
// use; greeks are per one unit of the underlying, theta per day and vega per volatility point.
const API = 'https://thalex.com/api/v2/public', WS = 'wss://thalex.com/ws/api/v2';
export const THALEX_UNDERLYINGS = Object.freeze({ BTC: 'BTCUSD', ETH: 'ETHUSD' });
export const YEAR_SECONDS = 365.25 * 86400;

export function underlyingOf(value = 'BTC') {
  const key = String(value).toUpperCase().replace(/USD$/, '').trim();
  const u = THALEX_UNDERLYINGS[key];
  if (!u) throw new Error('underlying must be BTC or ETH (Thalex lists options on both)');
  return u;
}

// Standard normal CDF (Abramowitz-Stegun 7.1.26 through erf; error below 1.5e-7) and density.
const erf = x => { const s = Math.sign(x), a = Math.abs(x), t = 1 / (1 + 0.3275911 * a); return s * (1 - (((((1.061405429 * t - 1.453152027) * t) + 1.421413741) * t - 0.284496736) * t + 0.254829592) * t * Math.exp(-a * a)); };
export const normCdf = x => 0.5 * (1 + erf(x / Math.SQRT2));
export const normPdf = x => Math.exp(-x * x / 2) / Math.sqrt(2 * Math.PI);

/** Black-76 with zero rates: value and greeks of one option on forward F, strike K, T years, volatility iv (decimal). */
export function black(type, F, K, T, iv) {
  const call = type === 'call';
  if (!(F > 0) || !(K > 0)) throw new Error('forward and strike must be positive');
  if (!(T > 0) || !(iv > 0)) {
    const value = Math.max(call ? F - K : K - F, 0);
    return { value, delta: value > 0 ? (call ? 1 : -1) : 0, gamma: 0, theta: 0, vega: 0 };
  }
  const sd = iv * Math.sqrt(T), d1 = (Math.log(F / K) + sd * sd / 2) / sd, d2 = d1 - sd;
  const value = call ? F * normCdf(d1) - K * normCdf(d2) : K * normCdf(-d2) - F * normCdf(-d1);
  return { value, delta: call ? normCdf(d1) : normCdf(d1) - 1, gamma: normPdf(d1) / (F * sd),
    theta: -F * normPdf(d1) * iv / (2 * Math.sqrt(T)) / 365.25, vega: F * normPdf(d1) * Math.sqrt(T) / 100 };
}

/** Probability the underlying ends above x at T under a lognormal with forward F and volatility iv. */
export const probAbove = (F, x, T, iv) => (x <= 0 ? 1 : normCdf((Math.log(F / x) - iv * iv * T / 2) / (iv * Math.sqrt(T))));

export function createThalex({ fetchImpl = fetch, now = () => Date.now(), sleep = ms => new Promise(r => setTimeout(r, ms)), WebSocketImpl = globalThis.WebSocket, gapMs = 260, api = API, ws = WS, history = 'https://thalextech.github.io' } = {}) {
  let chain = Promise.resolve(), last = 0;
  const cache = new Map();
  // One request at a time with a floor between them; the queue survives a failed call.
  function get(path, params = {}) {
    const run = async () => {
      const qs = new URLSearchParams(Object.entries(params).filter(([, v]) => v !== undefined && v !== null).map(([k, v]) => [k, String(v)])).toString();
      for (let attempt = 0; ; attempt++) {
        const wait = last + gapMs - now();
        if (wait > 0) await sleep(wait);
        last = now();
        const response = await fetchImpl(`${api}/${path}${qs ? `?${qs}` : ''}`, { headers: { accept: 'application/json' }, signal: AbortSignal.timeout(15000) });
        if (response.status === 429 && attempt < 2) { await sleep(Math.min(5000, 1000 * (Number(response.headers.get('retry-after')) || 1))); continue; }
        if (response.status === 429) throw new Error('Thalex is rate limiting this client; try again in a few seconds');
        const body = await response.json().catch(() => null);
        if (!response.ok) throw new Error(`Thalex returned HTTP ${response.status}`);
        if (body?.error) throw new Error(`Thalex: ${String(body.error.message || body.error.code || 'error').slice(0, 160)}`);
        return body?.result;
      }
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
  const instruments = () => cached('instruments', 60000, () => get('instruments'));
  const ticker = name => get('ticker', { instrument_name: name });
  const index = underlying => get('index', { underlying });
  const markHistory = (name, resolution, from, to) => get('mark_price_historical_data', { instrument_name: name, resolution, from, to });
  const indexHistory = (name, resolution, from, to) => get('index_price_historical_data', { index_name: name, resolution, from, to });

  /** Every listed option of one underlying from one live-feed message: name -> {at, mark, index, forward, iv, bid, ask}. */
  function optionsSnapshot(underlying, timeoutMs = 8000) {
    if (typeof WebSocketImpl !== 'function') return Promise.reject(new Error('This runtime has no WebSocket; the options snapshot needs Node 22 or later'));
    return new Promise((resolve, reject) => {
      const socket = new WebSocketImpl(ws), channel = `lwt_options.${underlying}.all.1000ms`, out = {};
      let seen = 0, settle = null;
      const done = (error, value) => { clearTimeout(timer); clearTimeout(settle); try { socket.close(); } catch {} error ? reject(error) : resolve(value); };
      const timer = setTimeout(() => done(new Error('Thalex sent no options snapshot within 8 seconds')), timeoutMs);
      socket.onopen = () => socket.send(JSON.stringify({ method: 'public/subscribe', params: { channels: [channel] }, id: 1 }));
      socket.onerror = () => done(new Error('Could not reach the Thalex options feed'));
      socket.onmessage = event => {
        let message; try { message = JSON.parse(event.data); } catch { return; }
        if (message.error) return done(new Error(`Thalex: ${String(message.error.message || 'subscribe failed').slice(0, 160)}`));
        const rows = message.channel_name === channel ? message.notification?.tickers : null;
        if (!rows) return;
        // A message carries the options that changed, so a quiet strike can be missing from one: two are merged.
        for (const [name, r] of Object.entries(rows)) if (Array.isArray(r)) out[name] = { at: r[0], mark: r[1], index: r[2], forward: r[3], iv: r[4], bid: Array.isArray(r[5]) ? r[5][0] : null, ask: Array.isArray(r[6]) ? r[6][0] : null };
        if (++seen >= 2) done(null, out); else settle = setTimeout(() => done(null, out), 1500);
      };
    });
  }
  /**
   * Thalex's published history of call and put implied volatility at a fixed delta and fixed tenors: the prepared
   * cache behind its skew page, not the trading API, so it needs no pacing. A reading is stamped at its bar's close,
   * one hour after the bar start the file records. The file is published after the fact; `source_through` says how far it goes.
   */
  async function skewHistory({ underlying = 'BTC', delta = 25 } = {}) {
    const coin = String(underlying).toUpperCase();
    if (!['BTC', 'ETH'].includes(coin)) throw new Error('underlying must be BTC or ETH');
    if (![15, 25, 35].includes(delta)) throw new Error('delta must be 15, 25 or 35: the deltas Thalex publishes');
    const base = `${history}/skew/history-cache/${coin.toLowerCase()}/`;
    const read = async url => { const response = await fetchImpl(url, { headers: { accept: 'application/json' }, signal: AbortSignal.timeout(15000) }); if (!response.ok) throw new Error(`Thalex history cache returned HTTP ${response.status}`); return response.json(); };
    const manifest = await read(`${base}manifest.json`), file = manifest?.prepared?.[String(delta)];
    if (manifest?.schema !== 'thalex-skew-history' || manifest.version !== 3 || typeof file !== 'string' || !/^[a-z0-9.-]+\.json$/.test(file)) throw new Error('The Thalex skew history cache has a shape this reader does not know');
    const data = await read(base + file);
    if (data?.version !== 1 || !Array.isArray(data.rows)) throw new Error('The Thalex skew history file has a shape this reader does not know');
    return { kind: 'skew_history', source: 'Thalex published skew history cache (thalextech.github.io)', underlying: coin, delta, source_through: Number.isFinite(manifest.sourceThrough?.marks) ? manifest.sourceThrough.marks : null,
      rows: data.rows.filter(x => Array.isArray(x) && [x[0], x[1], x[2], x[3]].every(Number.isFinite)).map(x => ({ time: x[0] + 3600, tenor_days: x[1], call_iv: x[2], put_iv: x[3] })).sort((a, b) => a.time - b.time) };
  }
  return { get, instruments, ticker, index, markHistory, indexHistory, optionsSnapshot, skewHistory };
}
