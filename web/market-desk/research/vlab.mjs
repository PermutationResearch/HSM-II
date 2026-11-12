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
const shape = (name, ok) => { if (!ok) throw new Error(`V-Lab ${name} response format changed; refusing to read it`); };

/**
 * get_volatility and the daily pull. Rows live in the evidence store (ev_ handles, immutable); <home>/vlab.sqlite
 * indexes them by name and day. A read takes the newest row on or before the asked day, so a replay never sees later
 * volatility.
 */
export function createVolatility({ mcp, evidence, home, now = () => Date.now(), tracked = [] }) {
  mkdirSync(home, { recursive: true, mode: 0o700 });
  const db = new DatabaseSync(join(home, 'vlab.sqlite'));
  db.exec('CREATE TABLE IF NOT EXISTS vlab_rows (key TEXT NOT NULL, day TEXT NOT NULL, evidence_id TEXT NOT NULL, PRIMARY KEY (key, day))');
  let credit = null;
  const keyOf = ({ ticker, model = 'GJR-GARCH', dataset_memo = null }) => [String(ticker).toUpperCase(), model, dataset_memo ?? ''].join('|');

  async function fetchRow(args, today) {
    const base = { ticker: args.ticker, model: args.model ?? 'GJR-GARCH', ...(args.dataset_memo ? { dataset_memo: args.dataset_memo } : {}) };
    const [series, params, forecast] = [await mcp.call('volatility.get', { ...base, limit: 30 }), await mcp.call('volatility.params', base), await mcp.call('volatility.forecast', base)];
    shape('volatility.get', Array.isArray(series?.data?.date) && Array.isArray(series?.data?.volatility) && series.data.date.length === series.data.volatility.length && series.data.date.length > 0);
    shape('volatility.params', params && typeof params === 'object');
    shape('volatility.forecast', forecast && typeof forecast === 'object');
    if (credit == null) { try { const info = await mcp.call('server.info', {}); credit = typeof info?.citation === 'string' ? info.citation : 'NYU Stern V-Lab (vlab.stern.nyu.edu)'; } catch { credit = 'NYU Stern V-Lab (vlab.stern.nyu.edu)'; } }
    const n = series.data.date.length;
    return { kind: 'vlab_volatility', source: 'NYU Stern V-Lab', provider: VLAB_MCP, server_version: mcp.version(), ticker: base.ticker, model: base.model, dataset_memo: base.dataset_memo ?? null,
      analysis_memo: series.analysis_memo ?? params.analysis_memo ?? null, as_of: series.data.date[n - 1], volatility: series.data.volatility[n - 1], unit: 'annualized, decimal (0.20 = 20%)',
      recent: series.data.date.slice(-10).map((d, i) => ({ date: d, volatility: series.data.volatility.slice(-10)[i] })), params, forecast, credit, fetched_day: today };
  }
  async function read(args, { asOf = now() } = {}) {
    if (typeof args?.ticker !== 'string' || !args.ticker.trim()) throw new Error('ticker is required, with its exchange suffix (AAPL:US)');
    const key = keyOf(args), today = day(asOf);
    const row = db.prepare('SELECT day, evidence_id FROM vlab_rows WHERE key=? AND day<=? ORDER BY day DESC LIMIT 1').get(key, today);
    if (row?.day === today) return { ...evidence.get(row.evidence_id).payload, evidence_id: row.evidence_id, cached: true };
    if (asOf < now() - 86_400_000) { if (row) return { ...evidence.get(row.evidence_id).payload, evidence_id: row.evidence_id, cached: true }; throw new Error(`No V-Lab row for ${args.ticker} on or before ${today}`); }
    const payload = await fetchRow(args, today), id = evidence.put({ tool: 'get_volatility', args: { ...args, day: today }, payload });
    db.prepare('INSERT OR REPLACE INTO vlab_rows (key, day, evidence_id) VALUES (?, ?, ?)').run(key, today, id);
    return { ...payload, evidence_id: id, cached: false };
  }
  const tool = {
    name: 'get_volatility',
    description: 'NYU Stern V-Lab volatility for one asset: the latest annualized volatility (decimal), the last 10 days, the fitted model parameters and V-Lab\'s own forecasts by horizon, as of V-Lab\'s last daily update. Ticker needs its exchange suffix (AAPL:US, SPX:IND). Model defaults to GJR-GARCH. Read from the desk\'s daily cache; credit V-Lab when quoting it.',
    inputSchema: { type: 'object', properties: { ticker: { type: 'string', maxLength: 40 }, model: { type: 'string', enum: ['GJR-GARCH', 'GARCH', 'EGARCH', 'ARCH', 'MF2-GARCH', 'APMEM'] }, dataset_memo: { type: 'string', maxLength: 40 } }, required: ['ticker'], additionalProperties: false },
    annotations: { readOnlyHint: true, openWorldHint: true },
    handler: args => read(args),
  };
  let lastDaily = null;
  async function daily() {
    const out = [];
    for (const t of tracked) { try { const r = await read(t); out.push({ ticker: t.ticker, model: t.model ?? 'GJR-GARCH', evidence_id: r.evidence_id, cached: r.cached }); } catch (e) { out.push({ ticker: t.ticker, error: String(e.message).slice(0, 200) }); } }
    lastDaily = { day: day(now()), at: new Date(now()).toISOString(), results: out };
    return lastDaily;
  }
  return {
    read, tool, daily, lastDaily: () => lastDaily,
    /** Check every hour; after hourUtc, run the day's pull once. */
    startDaily({ hourUtc = 12, everyMs = 3_600_000 } = {}) { const tick = () => { if (!tracked.length) return; const d = new Date(now()); if (d.getUTCHours() >= hourUtc && lastDaily?.day !== day(now())) daily().catch(() => {}); }; const timer = setInterval(tick, everyMs); timer.unref?.(); tick(); return () => clearInterval(timer); },
    close: () => db.close(),
  };
}
