// NYU Stern V-Lab volatility (owner, 2026-11-12). The research server reads V-Lab's MCP itself; the model never does.
// The model sees one small tool, get_volatility, with a stable schema. It reads the day's cached row and, only on a
// miss, calls V-Lab from the server and stores the result as an ev_ row before returning it. A daily job fills the
// rows for tracked names after V-Lab's update, so most reads never leave the desk, and a turn replayed later reads the
// row it read then, never newer volatility.
//
// Sign-in: OAuth 2.1 with PKCE and dynamic client registration (V-Lab's /.well-known/oauth-authorization-server). The
// owner signs in once in a browser; the server keeps the refresh token in <home>/vlab-auth.json (0600) and refreshes
// by itself. The callback path carries no workspace secret: a pending sign-in is matched by its single-use state.
//
// Version: V-Lab's MCP is pre-1.0 and may change. The client is pinned to one minor version and to the response shapes
// it reads; anything else fails loudly instead of being read loosely.
import { createHash, randomBytes } from 'node:crypto';
import { chmodSync, existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';

export const VLAB_ORIGIN = 'https://vlab.stern.nyu.edu', VLAB_MCP = `${VLAB_ORIGIN}/mcp`, VLAB_PINNED = '0.13.';
const SCOPE = 'openid profile email', b64url = buf => Buffer.from(buf).toString('base64url');

/** OAuth for one desk: register once, sign in once, refresh by itself. */
export function createVlabAuth({ home, redirectUri, fetchImpl = fetch, now = () => Date.now(), origin = VLAB_ORIGIN, resource = VLAB_MCP }) {
  const file = join(home, 'vlab-auth.json'), pending = new Map();
  const load = () => { try { return JSON.parse(readFileSync(file, 'utf8')); } catch { return {}; } };
  const save = state => { mkdirSync(home, { recursive: true, mode: 0o700 }); writeFileSync(file, JSON.stringify(state, null, 2), { mode: 0o600 }); chmodSync(file, 0o600); };
  const form = async (path, fields) => {
    const r = await fetchImpl(`${origin}${path}`, { method: 'POST', headers: { 'content-type': 'application/x-www-form-urlencoded', accept: 'application/json' }, body: new URLSearchParams(fields).toString(), signal: AbortSignal.timeout(15000) });
    const body = await r.json().catch(() => ({}));
    if (!r.ok) throw new Error(`V-Lab ${path} returned HTTP ${r.status}${body.error ? `: ${body.error}` : ''}`);
    return body;
  };
  const keep = (state, t) => save({ ...state, access_token: t.access_token, refresh_token: t.refresh_token ?? state.refresh_token, expires_at: now() + (Number(t.expires_in) || 3600) * 1000 });

  async function client() {
    const state = load();
    if (state.client_id && state.redirect_uri === redirectUri) return state;
    const r = await fetchImpl(`${origin}/register`, { method: 'POST', headers: { 'content-type': 'application/json' }, signal: AbortSignal.timeout(15000),
      body: JSON.stringify({ client_name: 'Research desk (local)', redirect_uris: [redirectUri], grant_types: ['authorization_code', 'refresh_token'], response_types: ['code'], token_endpoint_auth_method: 'none', scope: SCOPE }) });
    const body = await r.json().catch(() => ({}));
    if (!r.ok || !body.client_id) throw new Error(`V-Lab client registration returned HTTP ${r.status}`);
    const next = { client_id: body.client_id, redirect_uri: redirectUri };
    save(next);
    return next;
  }
  return {
    status() { const s = load(); return { signed_in: Boolean(s.refresh_token || s.access_token), expires_at: s.expires_at ?? null, registered: Boolean(s.client_id) }; },
    /** The authorize URL for a browser sign-in; the state is single use and expires in 10 minutes. */
    async signInUrl() {
      const { client_id } = await client(), state = b64url(randomBytes(24)), verifier = b64url(randomBytes(48));
      pending.set(state, { verifier, at: now() });
      const q = new URLSearchParams({ response_type: 'code', client_id, redirect_uri: redirectUri, scope: SCOPE, state, code_challenge: b64url(createHash('sha256').update(verifier).digest()), code_challenge_method: 'S256', resource });
      return `${origin}/authorize?${q}`;
    },
    /** The redirect back from V-Lab: a known, fresh state exchanges its code for tokens. */
    async callback({ state, code, error }) {
      const p = pending.get(state); pending.delete(state);
      if (!p || now() - p.at > 600_000) throw new Error('This V-Lab sign-in link is unknown or expired; start again');
      if (error || !code) throw new Error(`V-Lab sign-in was not completed${error ? `: ${error}` : ''}`);
      const c = await client();
      keep(c, await form('/token', { grant_type: 'authorization_code', code, redirect_uri: redirectUri, client_id: c.client_id, code_verifier: p.verifier, resource }));
      return this.status();
    },
    /** A current access token, refreshed a minute before it expires. */
    async token({ force = false } = {}) {
      const s = load();
      if (!s.access_token && !s.refresh_token) throw new Error('V-Lab is not signed in on this desk');
      if (!force && s.access_token && s.expires_at - now() > 60_000) return s.access_token;
      if (!s.refresh_token) throw new Error('V-Lab sign-in expired; sign in again');
      keep(s, await form('/token', { grant_type: 'refresh_token', refresh_token: s.refresh_token, client_id: s.client_id, resource }));
      return load().access_token;
    },
  };
}

/** A minimal MCP client over streamable HTTP, pinned to one server minor version. */
export function createVlabMcp({ auth, fetchImpl = fetch, url = VLAB_MCP, pinned = VLAB_PINNED }) {
  let session = null, version = null, id = 0;
  async function post(message, { retried = false } = {}) {
    const headers = { 'content-type': 'application/json', accept: 'application/json, text/event-stream', authorization: `Bearer ${await auth.token({ force: retried })}`, ...(session ? { 'mcp-session-id': session } : {}) };
    const r = await fetchImpl(url, { method: 'POST', headers, body: JSON.stringify(message), signal: AbortSignal.timeout(30000) });
    if (r.status === 401 && !retried) return post(message, { retried: true });
    if (r.status === 404 && session && message.method !== 'initialize') { session = null; await init(); return post(message, { retried }); }
    if (!r.ok && r.status !== 202) throw new Error(`V-Lab MCP returned HTTP ${r.status}`);
    session = r.headers.get('mcp-session-id') ?? session;
    if (message.id === undefined) return null;
    const text = await r.text(), json = (r.headers.get('content-type') || '').includes('text/event-stream')
      ? text.split('\n').filter(l => l.startsWith('data:')).map(l => { try { return JSON.parse(l.slice(5)); } catch { return null; } }).find(m => m?.id === message.id)
      : JSON.parse(text);
    if (json?.error) throw new Error(`V-Lab MCP: ${String(json.error.message ?? json.error.code).slice(0, 200)}`);
    return json?.result;
  }
  async function init() {
    const result = await post({ jsonrpc: '2.0', id: ++id, method: 'initialize', params: { protocolVersion: '2025-06-18', capabilities: {}, clientInfo: { name: 'research-desk', version: '1' } } });
    version = String(result?.serverInfo?.version ?? '');
    if (!version.startsWith(pinned)) { session = null; throw new Error(`V-Lab MCP is version ${version || 'unknown'}; this desk is pinned to ${pinned}x. Review its schemas before moving the pin.`); }
    await post({ jsonrpc: '2.0', method: 'notifications/initialized' });
  }
  return {
    version: () => version,
    /** The server's tool list (names and input schemas), for checking the pin against what is served. */
    async list() { if (!session) await init(); return (await post({ jsonrpc: '2.0', id: ++id, method: 'tools/list', params: {} }))?.tools ?? []; },
    /** One tool call; the result object (structuredContent, else the JSON in its text content). */
    async call(name, args = {}) {
      if (!session) await init();
      const result = await post({ jsonrpc: '2.0', id: ++id, method: 'tools/call', params: { name, arguments: args } });
      if (result?.isError) throw new Error(`V-Lab ${name}: ${String(result.content?.[0]?.text ?? 'error').slice(0, 200)}`);
      if (result?.structuredContent && typeof result.structuredContent === 'object') return result.structuredContent;
      const text = result?.content?.find(c => c?.type === 'text')?.text;
      try { return JSON.parse(text); } catch { throw new Error(`V-Lab ${name} returned no JSON result; the response format may have changed`); }
    },
  };
}

const day = ms => new Date(ms).toISOString().slice(0, 10);

// The provider's monthly point can be 21 or 22 sessions. Read only a published
// point, including for cached rows written before the horizon was recorded.
function publishedMonth(row) {
  const curve = row.forecast, horizons = curve?.horizon_days, values = curve?.vol;
  if (!Array.isArray(horizons) || !Array.isArray(values)) return row;
  const has = days => Number.isFinite(values[horizons.indexOf(days)]);
  const days = has(22) ? 22 : has(21) ? 21 : null;
  const vol = days === null ? null : values[horizons.indexOf(days)];
  return { ...row, forecast: { ...curve, month_horizon_days: days },
    forecast_pct: { ...row.forecast_pct, month: vol === null ? null : Math.round(vol * 10000) / 100 },
    expected_move_pct: { ...row.expected_move_pct, month: vol === null ? null : Math.round(vol * Math.sqrt(days / 252) * 10000) / 100 },
    expected_move_horizons: { day: 1, week: 5, month: days } };
}

// The tracked universe (owner, 2026-11-12: "both lists"): THELMA's model targets plus Hyperliquid's xyz stock perps,
// rebuilt each day so new names join and dropped ones leave. Commodities, FX and indices on xyz are left out: V-Lab
// would match a stock of the same ticker (xyz:GOLD is gold; GOLD:US is Barrick).
const NON_EQUITY = new Set(['GOLD', 'SILVER', 'CL', 'COPPER', 'NATGAS', 'PLATINUM', 'PALLADIUM', 'BRENTOIL', 'HO', 'JPY', 'EUR', 'GBP', 'XYZ100', 'SP500', 'JP225', 'KR200', 'NIFTY', 'DRAM', 'PURRDAT']);
export async function stockUniverse({ fetchImpl = fetch } = {}) {
  const symbols = new Set(), errors = [];
  try { const t = await (await fetchImpl('https://www.thelmafinance.com/data/model-targets.json', { signal: AbortSignal.timeout(20000) })).json(); for (const r of t?.model_targets?.rows ?? []) if (typeof r?.symbol === 'string') symbols.add(r.symbol.toUpperCase()); } catch (e) { errors.push(`thelma: ${e.message}`); }
  try {
    const m = await (await fetchImpl('https://api.hyperliquid.xyz/info', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ type: 'meta', dex: 'xyz' }), signal: AbortSignal.timeout(20000) })).json();
    for (const a of m?.universe ?? []) { const sym = String(a?.name ?? '').replace(/^xyz:/i, '').toUpperCase(); if (sym && !a.isDelisted && !NON_EQUITY.has(sym)) symbols.add(sym); }
  } catch (e) { errors.push(`hyperliquid: ${e.message}`); }
  return { symbols: [...symbols], errors };
}
/**
 * Reproducibility check from V-Lab's own numbers (2026-11-12, matched to 6 decimals on VOL.AAPL:US-HL.APMEM): the
 * forecast curve follows from the stored omega, persistence and delta (2 for the GARCH family) and current_vol. In daily
 * percent, mu_h^d = omega + persistence * mu_(h-1)^d from mu_1 = current_vol; each horizon is the square root of the mean
 * daily variance over its first N days, annualized by sqrt(252). A match means the stored parameters are the ones that
 * made V-Lab's forecast; a miss marks the row unverified. Models outside this recursion are not checked.
 */
export function reproduceForecast({ model, params, persistence, forecast }, { tolerance = 5e-5 } = {}) {
  const d = model === 'APMEM' ? params?.delta?.estimate : ['GARCH', 'GJR-GARCH'].includes(model) ? 2 : null, w = params?.omega?.estimate;
  if (!Number.isFinite(d) || !Number.isFinite(w) || !Number.isFinite(persistence) || !Number.isFinite(forecast?.current_vol) || !forecast.horizon_days?.length) return { status: 'not_checked', reason: `no closed-form recursion for ${model}` };
  // A fit at the unit-persistence bound (first pull, 2026-11-13: 10 of 256 rows, persistence reported as 1 and
  // alpha + beta + gamma/2 = 1 exactly) is forecast by V-Lab under another rule: USAR's curve falls where the recursion
  // rises. Those rows are boundary fits, not wrong parameters.
  if (persistence >= 0.999999) return { status: 'not_checked', reason: 'persistence at the unit bound; V-Lab forecasts boundary fits by another rule' };
  const toDaily = v => v * 100 / Math.sqrt(252), fromDaily = s => s * Math.sqrt(252) / 100, horizon = Math.max(...forecast.horizon_days.filter(h => h <= 252));
  let m = toDaily(forecast.current_vol) ** d; const variance = [];
  for (let h = 1; h <= horizon; h++) { if (h > 1) m = w + persistence * m; variance.push(m ** (2 / d)); }
  const recomputed = forecast.horizon_days.map(h => (h <= 252 ? Math.round(fromDaily(Math.sqrt(variance.slice(0, h).reduce((a, b) => a + b, 0) / h)) * 1e6) / 1e6 : null));
  const errors = recomputed.map((v, i) => (v == null || forecast.vol[i] == null ? 0 : Math.abs(v - forecast.vol[i]))), max = Math.max(...errors);
  return { status: max <= tolerance ? 'reproduced' : 'mismatch', max_error: Math.round(max * 1e7) / 1e7, recomputed };
}

const shape = (name, ok) => { if (!ok) throw new Error(`V-Lab ${name} response format changed; refusing to read it`); };

/**
 * get_volatility and the daily pull. Rows live in the evidence store (ev_ handles, immutable); <home>/vlab.sqlite
 * indexes them by name and day. A read takes the newest row on or before the asked day, so a replay never sees later
 * volatility.
 */
export function createVolatility({ mcp, evidence, home, now = () => Date.now(), tracked = [], universe = null, sleep = ms => new Promise(r => setTimeout(r, ms)), gapMs = 1000, price = null }) {
  mkdirSync(home, { recursive: true, mode: 0o700 });
  const db = new DatabaseSync(join(home, 'vlab.sqlite'));
  db.exec('CREATE TABLE IF NOT EXISTS vlab_rows (key TEXT NOT NULL, day TEXT NOT NULL, evidence_id TEXT NOT NULL, PRIMARY KEY (key, day)); CREATE TABLE IF NOT EXISTS vlab_map (symbol TEXT PRIMARY KEY, vlab_ticker TEXT, models TEXT NOT NULL, checked_day TEXT NOT NULL)');
  let credit = null;
  const keyOf = ({ ticker, model = 'GJR-GARCH', dataset_memo = null }) => [String(ticker).toUpperCase(), model, dataset_memo ?? ''].join('|');
  function signInUnavailable(error, args = {}) {
    const reason = String(error?.message ?? error);
    if (!/V-Lab (?:is not signed in|sign-in expired|MCP returned HTTP 401|\/token returned HTTP (?:400|401))/.test(reason)) return null;
    return { kind: 'vlab_volatility', status: 'unavailable', symbol: args.symbol ?? args.ticker ?? null,
      source: 'NYU Stern V-Lab', provider: VLAB_MCP, as_of: null, params_as_of: null,
      volatility_pct: null, expected_move_pct: null, forecast: null, verified: false,
      reproduction: { status: 'not_checked', reason: 'No authenticated V-Lab observation was retrieved' },
      reason: reason.slice(0, 240), sign_in_path: 'vlab/sign-in',
      next_step: 'Sign in to NYU Stern V-Lab on this desk, then rerun the study. No current volatility or expected move was retrieved.' };
  }

  // Shapes as served by 0.13.0 (checked live 2026-11-12): volatility.get {result_date, data:{date[], volatility[], type[]}}
  // where result_date is the last refit (about weekly) and the points after it, typed 'forecast', are V-Lab's daily values
  // filtered forward with that refit's parameters (current_vol is the newest; checked on 256 live rows 2026-11-12, every
  // step backs out a non-negative shock term); volatility.params {params:{name:{estimate, std_error}},
  // persistence, half_life}; volatility.forecast {current_vol, forecast:{horizon[], vol[]}}. V-Lab keeps no parameter
  // history, so these rows are the only record of what the fit was on a given day.
  async function fetchRow(args, today) {
    const base = { ticker: args.ticker, model: args.model ?? 'GJR-GARCH', ...(args.dataset_memo ? { dataset_memo: args.dataset_memo } : {}) };
    const [series, fit, forecast] = [await mcp.call('volatility.get', { ...base, limit: 260 }), await mcp.call('volatility.params', base), await mcp.call('volatility.forecast', base)];
    const d = series?.data, list = k => Array.isArray(d?.[k]) && d[k].length === d?.date?.length;
    shape('volatility.get', typeof series?.result_date === 'string' && list('date') && list('volatility') && list('type') && d.date.length > 0);
    shape('volatility.params', fit?.params && typeof fit.params === 'object' && Object.values(fit.params).every(v => Number.isFinite(v?.estimate)));
    shape('volatility.forecast', Number.isFinite(forecast?.current_vol) && Array.isArray(forecast?.forecast?.horizon) && Array.isArray(forecast?.forecast?.vol) && forecast.forecast.horizon.length === forecast.forecast.vol.length);
    if (credit == null) { try { const info = await mcp.call('server.info', {}); credit = typeof info?.citation === 'string' ? info.citation : 'NYU Stern V-Lab (vlab.stern.nyu.edu)'; } catch { credit = 'NYU Stern V-Lab (vlab.stern.nyu.edu)'; } }
    const rows = d.date.map((date, i) => ({ date, volatility: d.volatility[i], type: d.type[i] })), fitted = rows.filter(r => r.type !== 'forecast');
    const params = Object.fromEntries(Object.entries(fit.params).map(([k, v]) => [k, { estimate: v.estimate, std_error: v.std_error ?? null, t_stat: Number.isFinite(v.std_error) && v.std_error > 0 ? Math.round(v.estimate / v.std_error * 100) / 100 : null }]));
    // Plain answers (owner, 2026-11-12: "people won't write V-Lab APMEM"): volatility now in percent, where it sits in its
    // own past year, V-Lab's forecast by horizon, and the expected move over a day, a week and a month, sigma_h*sqrt(h/252)
    // with sigma_h V-Lab's cumulative-average forecast for that horizon. "Now" is the newest daily value, never the refit
    // day's: that one was a median 8.5% off current_vol on the first live pull.
    const newest = rows.at(-1), latest = newest?.volatility, year = rows.slice(-252).map(r => r.volatility), pct = v => (Number.isFinite(v) ? Math.round(v * 10000) / 100 : null);
    const at = h => forecast.forecast.vol[forecast.forecast.horizon.indexOf(h)], move = h => (Number.isFinite(at(h)) ? Math.round(at(h) * Math.sqrt(h / 252) * 10000) / 100 : null);
    const plain = { volatility_pct: pct(latest), percentile_1y: Number.isFinite(latest) && year.length >= 60 ? Math.round(year.filter(v => v <= latest).length / year.length * 100) : null,
      forecast_pct: { day: pct(at(1)), week: pct(at(5)), month: pct(at(22)), six_months: pct(at(126)), year: pct(at(252)) },
      expected_move_pct: { day: move(1), week: move(5), month: move(22) } };
    const row = { kind: 'vlab_volatility', ...plain, source: 'NYU Stern V-Lab', provider: VLAB_MCP, server_version: mcp.version(), ticker: series.ticker ?? base.ticker, asset_name: series.asset_name ?? null, model: series.model ?? base.model,
      dataset: series.dataset ?? null, analysis_memo: series.analysis_memo ?? null, as_of: newest?.date ?? series.result_date, params_as_of: series.result_date, unit: 'annualized, decimal (0.20 = 20%)',
      latest_fitted: fitted.at(-1) ?? null, next_forecasts: rows.filter(r => r.type === 'forecast'), recent: rows.slice(-10).map(r => ({ ...r, type: r.type === 'forecast' ? 'daily_since_refit' : 'fitted' })),
      params, persistence: fit.persistence ?? null, half_life_days: fit.half_life ?? null,
      forecast: { current_vol: forecast.current_vol, horizon_days: forecast.forecast.horizon, vol: forecast.forecast.vol, note: 'cumulative-average term structure over the next N trading days, V-Lab\'s own' },
      units: { volatility_pct: 'annualized percent', percentile_1y: 'percentile from 0 to 100', forecast_pct: 'annualized percent by trading-day horizon', expected_move_pct: 'percent over the named trading-day horizon' },
      assumption: 'Expected moves use the model cumulative-average annualized forecast times sqrt(horizon / 252 trading days); one standard deviation, not a price target or guarantee.',
      verification_scope: 'Parameter-to-forecast reproduction only; not predictive accuracy or independent market validation.',
      note: series.data_note ?? null, credit, fetched_day: today };
    row.reproduction = reproduceForecast(row);
    if (row.reproduction.status === 'mismatch') row.verified = false;
    return publishedMonth(row);
  }
  async function read(args, { asOf = now() } = {}) {
    if (typeof args?.ticker !== 'string' || !args.ticker.trim()) throw new Error('ticker is required, with its exchange suffix (AAPL:US)');
    const key = keyOf(args), today = day(asOf);
    const row = db.prepare('SELECT day, evidence_id FROM vlab_rows WHERE key=? AND day<=? ORDER BY day DESC LIMIT 1').get(key, today);
    if (row?.day === today) return publishedMonth({ ...evidence.get(row.evidence_id).payload, evidence_id: row.evidence_id, cached: true });
    if (asOf < now() - 86_400_000) { if (row) return publishedMonth({ ...evidence.get(row.evidence_id).payload, evidence_id: row.evidence_id, cached: true }); throw new Error(`No V-Lab row for ${args.ticker} on or before ${today}`); }
    const payload = await fetchRow(args, today), id = evidence.put({ tool: 'get_volatility', args: { ...args, day: today }, payload });
    db.prepare('INSERT OR REPLACE INTO vlab_rows (key, day, evidence_id) VALUES (?, ?, ?)').run(key, today, id);
    return { ...payload, evidence_id: id, cached: false };
  }
  /** A plain symbol (NVDA, SPX) to its V-Lab listing: SYM:US first, else the first listing of that symbol with volatility analyses. */
  async function listing(symbol) {
    const s = String(symbol).trim().toUpperCase();
    if (s.includes(':')) return { ticker: s, models: [] };
    const us = await resolve(s);
    if (us) return us;
    const r = await mcp.call('search.assets', { ticker: s, include_analyses: true, application_filter: 'Volatility Analysis', limit: 5 });
    const hit = (r?.results ?? []).find(x => String(x?.ticker ?? '').startsWith(`${s}:`) && x.analyses?.['Volatility Analysis']);
    if (!hit) throw new Error(`V-Lab has no volatility analysis for ${s}`);
    return { ticker: hit.ticker, models: [...new Set(hit.analyses['Volatility Analysis'].model ?? [])] };
  }
  /** The plain read: the best model V-Lab fits for the name (APMEM, from the daily range, else GJR-GARCH), and dollar moves at the latest price. */
  async function lookup({ symbol, ticker, model } = {}) {
    const name = symbol ?? ticker;
    if (typeof name !== 'string' || !name.trim()) throw new Error('symbol is required (NVDA, SPX)');
    const hit = await listing(name), chosen = model ?? (hit.models.includes('APMEM') ? 'APMEM' : 'GJR-GARCH'), row = await read({ ticker: hit.ticker, model: chosen });
    let last = null; try { last = price && hit.ticker.endsWith(':US') ? await price(hit.ticker.split(':')[0]) : null; } catch { last = null; }
    const usd = Number.isFinite(last) ? Object.fromEntries(Object.entries(row.expected_move_pct ?? {}).map(([k, v]) => [k, Number.isFinite(v) ? Math.round(last * v) / 100 : null])) : null;
    return { ...row, ...(usd ? { last_price: last, expected_move_usd: usd } : {}) };
  }
  /** Compact risk context, including failed checks and sign-in recovery; null for other source failures. */
  async function context(symbol) {
    try {
      const r = await lookup({ symbol });
      return { volatility_pct: r.volatility_pct, percentile_1y: r.percentile_1y, expected_move_month_pct: r.expected_move_pct?.month ?? null, expected_move_month_days: r.expected_move_horizons?.month ?? null,
        model: r.model, as_of: r.as_of, params_as_of: r.params_as_of, fetched_day: r.fetched_day,
        evidence_id: r.evidence_id, source: 'NYU Stern V-Lab', unit: r.unit,
        units: { volatility_pct: 'annualized percent', percentile_1y: 'percentile from 0 to 100', expected_move_month_pct: r.expected_move_horizons?.month ? `percent over ${r.expected_move_horizons.month} trading days` : 'percent; monthly horizon unavailable' },
        verified: r.verified ?? null, reproduction: r.reproduction, verification_scope: r.verification_scope ?? 'Parameter-to-forecast reproduction only; not predictive accuracy or independent market validation.',
        assumption: r.assumption ?? 'Expected moves scale annualized volatility by sqrt(horizon / 252 trading days); not a price target or guarantee.' };
    } catch (error) { return signInUnavailable(error, { symbol }); }
  }
  const tool = {
    name: 'get_volatility',
    description: 'How volatile a stock, ETF or index is now and is expected to be: annualized volatility in percent, where it sits in its own past year (percentile), the forecast for the next day, week, month, six months and year, and the expected move over a day, a week and a month in percent and dollars. Use for "how volatile/risky is X", "is X riskier than usual", "how big a move should I expect". Plain symbols work (NVDA, SPX). Models from NYU Stern V-Lab, chosen automatically; credit V-Lab and state as_of (the date of its newest daily value; the model itself is refit about weekly, params_as_of).',
    inputSchema: { type: 'object', properties: { symbol: { type: 'string', maxLength: 40 }, model: { type: 'string', enum: ['GJR-GARCH', 'GARCH', 'EGARCH', 'APMEM'] } }, required: ['symbol'], additionalProperties: false },
    annotations: { readOnlyHint: true, openWorldHint: true },
    handler: async args => {
      try { return await lookup(args); }
      catch (error) { const unavailable = signInUnavailable(error, args); if (unavailable) return unavailable; throw error; }
    },
  };
  let lastDaily = null, running = false;
  /** A symbol's V-Lab listing (SYM:US, an equity, ETF or receipt) and its volatility models; looked up once a week. */
  async function resolve(symbol) {
    const row = db.prepare('SELECT vlab_ticker, models, checked_day FROM vlab_map WHERE symbol=?').get(symbol);
    if (row && (Date.parse(day(now())) - Date.parse(row.checked_day)) < 7 * 86_400_000) return row.vlab_ticker ? { ticker: row.vlab_ticker, models: JSON.parse(row.models) } : null;
    const r = await mcp.call('search.assets', { ticker: symbol, include_analyses: true, application_filter: 'Volatility Analysis', limit: 5 });
    const hit = (r?.results ?? []).find(x => x?.ticker === `${symbol}:US` && ['Equities', 'ETFs', 'Depositary Receipts'].includes(x.asset_class));
    const models = [...new Set(hit?.analyses?.['Volatility Analysis']?.model ?? [])];
    db.prepare('INSERT OR REPLACE INTO vlab_map (symbol, vlab_ticker, models, checked_day) VALUES (?, ?, ?, ?)').run(symbol, hit?.ticker ?? null, JSON.stringify(models), day(now()));
    return hit ? { ticker: hit.ticker, models } : null;
  }
  /** One pass: the day's universe resolved to V-Lab, GJR-GARCH for each and APMEM where V-Lab fits it, one name a second. */
  async function daily() {
    if (running) return lastDaily;
    running = true;
    const started = now(), jobs = [...tracked], errors = [];
    try {
      let unmatched = 0, symbols = [];
      if (universe) { const u = await universe(); symbols = u.symbols ?? []; errors.push(...(u.errors ?? [])); }
      for (const symbol of symbols) {
        try { const hit = await resolve(symbol); await sleep(gapMs); if (!hit) { unmatched++; continue; } jobs.push({ ticker: hit.ticker }); if (hit.models.includes('APMEM')) jobs.push({ ticker: hit.ticker, model: 'APMEM' }); }
        catch (e) { errors.push(`${symbol}: ${String(e.message).slice(0, 160)}`); }
      }
      let fetched = 0, cached = 0;
      for (const job of jobs) {
        for (let attempt = 0; attempt < 2; attempt++) {
          try { const r = await read(job); if (r.cached) cached++; else { fetched++; await sleep(gapMs); } break; }
          catch (e) { if (attempt === 0 && /HTTP 429/.test(e.message)) { await sleep(60_000); continue; } errors.push(`${job.ticker} ${job.model ?? 'GJR-GARCH'}: ${String(e.message).slice(0, 160)}`); break; }
        }
      }
      lastDaily = { day: day(now()), started_at: new Date(started).toISOString(), finished_at: new Date(now()).toISOString(), universe: symbols.length, unmatched, rows: jobs.length, fetched, cached, errors: errors.slice(0, 50), error_count: errors.length };
      return lastDaily;
    } finally { running = false; }
  }
  return {
    read, lookup, context, tool, daily, lastDaily: () => lastDaily,
    /** Check every hour; after hourUtc, run the day's pull once. */
    startDaily({ hourUtc = 12, everyMs = 3_600_000 } = {}) { const tick = () => { if (!tracked.length && !universe) return; const d = new Date(now()); if (d.getUTCHours() >= hourUtc && lastDaily?.day !== day(now())) daily().catch(() => {}); }; const timer = setInterval(tick, everyMs); timer.unref?.(); tick(); return () => clearInterval(timer); },
    close: () => db.close(),
  };
}
