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

// Skew rebuilt from hourly option marks for the days after Thalex's published file (2026-11-21). The desk makes a new
// reader per read, so fetched hours live here for the process, keyed by API base: a past hour never changes, and
// today's reading hour is pinned for an hour (TODAY), so today's marks refresh hourly. Rebuilding reaches back 30 days at most.
const MARKS = new Map(), TODAY = new Map(), SKEW_TENORS = [30, 90], REBUILD_DAYS = 30, HOUR = 3600;
const invCdf = p => { let lo = -8, hi = 8; for (let i = 0; i < 60; i++) { const m = (lo + hi) / 2; if (normCdf(m) < p) lo = m; else hi = m; } return (lo + hi) / 2; };
// IV at x (|delta| in percent) between the points on either side of it, never beyond them.
function onSmile(points, x) {
  let below = null, above = null;
  for (const p of points) { if (p.x <= x && (!below || p.x > below.x)) below = p; if (p.x >= x && (!above || p.x < above.x)) above = p; }
  return !below || !above ? null : above.x === below.x ? (below.iv + above.iv) / 2 : below.iv + (above.iv - below.iv) * (x - below.x) / (above.x - below.x);
}
// IV at a tenor between the readable expiries on either side in total variance (σ²T linear in T), or from one expiry within half to twice the tenor.
function atTenor(smiles, type, x, tenor) {
  let near = null, far = null;
  for (const s of smiles) { const iv = onSmile(s[type], x); if (iv === null) continue; if (s.days <= tenor && (!near || s.days > near.days)) near = { days: s.days, iv }; if (s.days > tenor && (!far || s.days < far.days)) far = { days: s.days, iv }; }
  if (near && far) return Math.sqrt((near.iv ** 2 * near.days + (far.iv ** 2 * far.days - near.iv ** 2 * near.days) * (tenor - near.days) / (far.days - near.days)) / tenor);
  const one = [near, far].filter(s => s && s.days >= tenor / 2 && s.days <= tenor * 2).sort((a, b) => Math.abs(a.days - tenor) - Math.abs(b.days - tenor))[0];
  return one ? one.iv : null;
}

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
   * one hour after the bar start the file records. The file is published after the fact; `source_through` says how far it goes,
   * and the days after it are rebuilt from the trading API (`rebuildSkew`), marked `rebuilt: true` and by `rebuilt_from`/`rebuilt_through`.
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
    const through = Number.isFinite(manifest.sourceThrough?.marks) ? manifest.sourceThrough.marks : null;
    const rows = data.rows.filter(x => Array.isArray(x) && [x[0], x[1], x[2], x[3]].every(Number.isFinite)).map(x => ({ time: x[0] + 3600, tenor_days: x[1], call_iv: x[2], put_iv: x[3] })).sort((a, b) => a.time - b.time);
    // The hours after the file (its last bar start, or sourceThrough if later) are rebuilt from the API. A published row wins
    // where both exist; a failed rebuild leaves the published rows and says why.
    let rebuilt = [], rebuild_error = null;
    try { rebuilt = await rebuildSkew(coin, delta, Math.max(through ?? -Infinity, rows.length ? rows.at(-1).time - HOUR : -Infinity)); } catch (error) { rebuild_error = String(error?.message ?? error).slice(0, 200); }
    const published = new Set(rows.map(r => `${r.time}|${r.tenor_days}`));
    rebuilt = rebuilt.filter(r => !published.has(`${r.time}|${r.tenor_days}`));
    return { kind: 'skew_history', source: `Thalex published skew history cache (thalextech.github.io)${rebuilt.length ? ', later days rebuilt from Thalex public option marks' : ''}`, underlying: coin, delta, source_through: through,
      rebuilt_from: rebuilt.length ? rebuilt[0].time : null, rebuilt_through: rebuilt.length ? rebuilt.at(-1).time : null, ...(rebuild_error ? { rebuild_error } : {}),
      rows: [...rows, ...rebuilt].sort((a, b) => a.time - b.time) };
  }

  /** Values at the given bar starts from one hourly call over their span, remembered per series; null where Thalex has no bar. */
  async function hourly(key, hours, load, pick) {
    const id = `${api}|${key}`, memo = MARKS.get(id) ?? MARKS.set(id, new Map()).get(id), missing = hours.filter(h => !memo.has(h));
    if (missing.length) {
      const got = new Map((await load(Math.min(...missing), Math.max(...missing) + HOUR) ?? []).filter(Array.isArray).map(r => [r[0], pick(r)]));
      for (const h of missing) memo.set(h, Number.isFinite(got.get(h)) ? got.get(h) : null);
    }
    return new Map(hours.map(h => [h, memo.get(h)]));
  }
  /**
   * One side of one expiry's smile at the given hours: strikes in the moneyness band where the delta can fall (vols 20% to
   * 150%) plus one beyond each end, fetched outward from a first guess until every hour has a strike on either side of the
   * delta or the band runs out. Points carry |delta| in percent from each option's own closing mark IV.
   */
  async function smileSide(expiry, options, type, hours, delta, forward) {
    const T = h => (expiry - h - HOUR) / YEAR_SECONDS, d1 = invCdf(type === 'call' ? delta / 100 : 1 - delta / 100), K = (F, t, s) => F * Math.exp(-d1 * s * Math.sqrt(t) + s * s * t / 2);
    const Fs = hours.map(h => forward.get(h)), Ts = hours.map(T);
    let lo = Infinity, hi = 0;
    for (const F of [Math.min(...Fs), Math.max(...Fs)]) for (const t of [Math.min(...Ts), Math.max(...Ts)]) for (let s = 0.2; s < 1.55; s += 0.1) { const k = K(F, t, s); lo = Math.min(lo, k); hi = Math.max(hi, k); }
    const all = options.sort((a, b) => a.strike_price - b.strike_price), first = all.findIndex(o => o.strike_price >= lo), last = all.findLastIndex(o => o.strike_price <= hi);
    const band = all.slice(Math.max(0, (first < 0 ? all.length : first) - 1), last + 2);
    if (!band.length) return [];
    const guess = K(Fs.reduce((a, b) => a + b) / Fs.length, Ts.reduce((a, b) => a + b) / Ts.length, 0.5), got = [];
    let a = band.reduce((best, o, i) => (Math.abs(o.strike_price - guess) < Math.abs(band[best].strike_price - guess) ? i : best), 0), b = a;
    const take = async i => { const o = band[i], iv = await hourly(o.instrument_name, hours, (f, t) => markHistory(o.instrument_name, '1h', f, t).then(r => r?.mark), r => r[8]);
      got.push({ strike: o.strike_price, at: new Map(hours.filter(h => iv.get(h) > 0 && (o.create_time ?? 0) <= h + HOUR).map(h => [h, Math.abs(black(type, forward.get(h), o.strike_price, T(h), iv.get(h)).delta) * 100])), iv }); };
    await take(a);
    for (;;) {
      let low = false, high = false;
      for (const h of hours) { const xs = got.map(p => p.at.get(h)).filter(Number.isFinite); low ||= !xs.some(x => x <= delta); high ||= !xs.some(x => x >= delta); }
      // A smaller |delta| is a higher call strike or a lower put strike.
      const up = (type === 'call' ? low : high) && b + 1 < band.length, down = (type === 'call' ? high : low) && a > 0;
      if (!up && !down) break;
      if (up) await take(++b);
      if (down) await take(--a);
    }
    return got;
  }
  /**
   * Call and put IV at ±delta and 30 and 90 days, one reading per UTC day after `after` (a bar start): the day's last full
   * hour, today's latest. Each listed option is placed on its expiry's smile by the Black-76 delta of its own closing mark IV,
   * with the index at that hour standing in for the forward (Thalex's historical API gives no forward); the smile is read
   * between strikes and the tenor between expiries in total variance, as Deribit skew is rebuilt from trades. Expiries
   * under 2 days are skipped; only expiries that can bracket a tenor are fetched; a day that cannot be read is left out.
   */
  async function rebuildSkew(coin, delta, after) {
    const nowS = Math.floor(now() / 1000), full = Math.floor(nowS / HOUR) * HOUR - HOUR, ul = THALEX_UNDERLYINGS[coin], pinId = `${api}|${ul}`;
    let pin = TODAY.get(pinId);
    if (!pin || nowS - pin.at >= HOUR || Math.floor(pin.hour / 86400) !== Math.floor(full / 86400)) TODAY.set(pinId, pin = { hour: full, at: nowS });
    const hours = [];
    for (let d = Math.max(Math.floor(after / 86400), Math.floor(nowS / 86400) - REBUILD_DAYS) * 86400; d <= full; d += 86400) { const h = d + 23 * HOUR <= full ? d + 23 * HOUR : pin.hour; if (h > after && h >= d) hours.push(h); }
    if (!hours.length) return [];
    const index = await hourly(`index:${ul}`, hours, (f, t) => indexHistory(ul, '1h', f, t).then(r => r?.index), r => r[4]), forward = new Map([...index].filter(([, F]) => F > 0));
    const expiries = new Map();
    for (const o of await instruments() ?? []) {
      if (o?.type !== 'option' || o.underlying !== ul || !(o.strike_price > 0) || !Number.isFinite(o.expiration_timestamp) || !['call', 'put'].includes(o.option_type)) continue;
      const e = expiries.get(o.expiration_timestamp) ?? expiries.set(o.expiration_timestamp, { expiry: o.expiration_timestamp, listed: Infinity, call: [], put: [], hours: new Set() }).get(o.expiration_timestamp);
      e.listed = Math.min(e.listed, o.create_time ?? 0); e[o.option_type].push(o);
    }
    // The expiries on either side of each tenor at each hour, among those listed by then (or the one within half to twice it).
    for (const h of forward.keys()) {
      const days = e => (e.expiry - h - HOUR) / 86400, open = [...expiries.values()].filter(e => e.listed <= h + HOUR && days(e) >= 2);
      for (const tenor of SKEW_TENORS) {
        const near = open.filter(e => days(e) <= tenor).sort((x, y) => days(y) - days(x))[0], far = open.filter(e => days(e) > tenor).sort((x, y) => days(x) - days(y))[0];
        for (const e of near && far ? [near, far] : [near, far].filter(e => e && days(e) >= tenor / 2 && days(e) <= tenor * 2)) e.hours.add(h);
      }
    }
    const smiles = [];
    for (const e of expiries.values()) if (e.hours.size) { const hs = [...e.hours].sort((x, y) => x - y); smiles.push({ expiry: e.expiry, C: await smileSide(e.expiry, e.call, 'call', hs, delta, forward), P: await smileSide(e.expiry, e.put, 'put', hs, delta, forward) }); }
    const rows = [], r6 = x => Math.round(x * 1e6) / 1e6;
    for (const h of forward.keys()) {
      const at = smiles.map(s => ({ days: (s.expiry - h - HOUR) / 86400, C: s.C.filter(p => p.at.has(h)).map(p => ({ x: p.at.get(h), iv: p.iv.get(h) })), P: s.P.filter(p => p.at.has(h)).map(p => ({ x: p.at.get(h), iv: p.iv.get(h) })) })).filter(s => s.days >= 2);
      for (const tenor of SKEW_TENORS) { const call = atTenor(at, 'C', delta, tenor), put = atTenor(at, 'P', delta, tenor); if (call !== null && put !== null) rows.push({ time: h + HOUR, tenor_days: tenor, call_iv: r6(call), put_iv: r6(put), rebuilt: true }); }
    }
    return rows;
  }
  return { get, instruments, ticker, index, markHistory, indexHistory, optionsSnapshot, skewHistory };
}
