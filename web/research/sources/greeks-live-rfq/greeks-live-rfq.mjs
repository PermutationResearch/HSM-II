// Greeks.live block RFQ (2026-11-09): the Deribit-linked RFQ gateway at rfq.greeks.live, JSON-RPC 2.0 over HTTP POST
// to one URL (docs: greekslive.gitbook.io/greeks-live-block-trade-api-en-v2). Its method names are its own and begin
// with a slash: /public/login, /private/inquiries. Deribit's names (public/auth, public/get_time) and slash-less names
// answer 10026 "The method is illegal"; verified live on 2026-11-09, where /private/inquiries without a token answered
// 10004 "Authentication failed" and /public/login without params 10013. GET on any path answers 10005 "URL error".
// Login sends the Greeks.live API key and secret as params (no signature) and returns an access token good for
// expire_in seconds, sent back as the Access-Token header. This reader only reads: it never creates, cancels or quotes.
const PROD = 'https://rfq.greeks.live/deribit/api/v2/';
export const GREEKS_LIVE_METHODS = Object.freeze({ login: '/public/login', inquiries: '/private/inquiries', accounts: '/private/deribit_accounts' });
const CURRENCIES = ['BTC', 'ETH'];
const num = v => { const n = Number(v); return v !== null && v !== undefined && Number.isFinite(n) ? n : null; };

export function createGreeksLiveRfq({ fetchImpl = fetch, env = process.env, now = () => Date.now() } = {}) {
  const url = env.GREEKS_LIVE_RFQ_URL || PROD, key = env.GREEKS_LIVE_API_KEY || '', secret = env.GREEKS_LIVE_API_SECRET || '';
  let id = 0, session = null;

  async function rpc(method, params = {}, token = null) {
    const response = await fetchImpl(url, { method: 'POST', signal: AbortSignal.timeout(10000),
      headers: { 'content-type': 'application/json', accept: 'application/json', ...(token ? { 'Access-Token': token } : {}) },
      body: JSON.stringify({ jsonrpc: '2.0', id: ++id, method, params }) });
    let body = null;
    try { body = await response.json(); } catch {}
    if (!response.ok || !body) throw new Error(`Greeks.live ${method} returned HTTP ${response.status}`);
    // Errors carry a code and message (msg in the docs) with result null; success carries result.
    if (body.result === undefined || body.result === null) {
      const code = num(body.code ?? body.error?.code);
      throw Object.assign(new Error(`Greeks.live ${method}: ${code ?? 'error'} ${String(body.message || body.msg || body.error?.message || 'no result').slice(0, 160)}`), { code });
    }
    return body.result;
  }

  async function token() {
    if (!key || !secret) throw new Error('Greeks.live RFQ needs GREEKS_LIVE_API_KEY and GREEKS_LIVE_API_SECRET (a Greeks.live API key bound to your Deribit account) in the workspace environment');
    if (session && now() < session.until) return session.token;
    const r = await rpc(GREEKS_LIVE_METHODS.login, { auth_type: 'api', api_key: key, api_secret: secret });
    if (!r?.access_token) throw new Error('Greeks.live login returned no access_token');
    session = { token: r.access_token, until: now() + Math.max(60, (num(r.expire_in) ?? 3600) - 60) * 1000 };
    return session.token;
  }

  // A token the server stopped honouring (10004) is dropped and login runs once more.
  async function call(method, params) {
    try { return await rpc(method, params, await token()); }
    catch (e) { if (e.code !== 10004 || !session) throw e; session = null; return rpc(method, params, await token()); }
  }

  /** The RFQ inquiries the account can see for BTC or ETH. A counterparty name is kept only when it is not anonymous. */
  async function inquiries({ currency = 'BTC' } = {}) {
    const c = String(currency ?? 'BTC').toUpperCase();
    if (!CURRENCIES.includes(c)) throw new Error('currency must be BTC or ETH (the Greeks.live RFQ lists both)');
    const rows = await call(GREEKS_LIVE_METHODS.inquiries, { currency: c });
    return (Array.isArray(rows) ? rows : []).map(r => ({ inquiry_id: r.inquiry_id, currency: r.currency ?? c, direction: r.direction, quantity: num(r.quantity), filled_quantity: num(r.filled_quantity),
      status: r.status ?? null, anonymous: r.is_anonymous !== false, user_name: r.is_anonymous === false ? r.user_name ?? null : null, created: num(r.create_timestamp), expires: num(r.expire_timestamp),
      legs: (r.legs || []).map(l => ({ instrument: l.instrument, size: num(l.size), direction: l.direction })) }));
  }

  return { configured: Boolean(key && secret), url, inquiries, accounts: () => call(GREEKS_LIVE_METHODS.accounts, {}) };
}
