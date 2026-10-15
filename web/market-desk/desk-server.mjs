// Owner-only local web page for connecting Robinhood and a wallet (CONNECT_FLOW.md). Separate from the public data
// server on purpose: brokerage data must never reach /mcp or a public page. It listens on 127.0.0.1 only and requires
// the right Host header. Every /api call needs this launch's random token and, when the browser sends one, a matching
// Origin. The OAuth callback is bound by its single-use state.
import { createServer } from 'node:http';
import { randomBytes, timingSafeEqual } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { ROBINHOOD_MCP_URL, discover, register, authorizeUrl, exchangeCode, pkcePair, createBrokerClient } from './broker-mcp.mjs';
import { createConnections, LEVEL_TOOLS } from './desk-connect.mjs';
import { createCouncil } from './harness-council.mjs';
import { status as stackStatus } from './desk-services.mjs';

const ROOT = dirname(fileURLToPath(import.meta.url));
// Fixed so the redirect URI registered with Robinhood stays the same between launches; override with MARKET_DESK_PORT.
export const DEFAULT_PORT = Number(process.env.MARKET_DESK_PORT) || 8776;
const OAUTH_KEY = 'robinhood-oauth', TOKENS_KEY = 'robinhood-tokens';
const STATIC = { '/': ['connect.html', 'text/html; charset=utf-8'], '/connect.js': ['connect.js', 'text/javascript; charset=utf-8'], '/connect.css': ['connect.css', 'text/css; charset=utf-8'] };
const SECURITY_HEADERS = {
  'content-security-policy': "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'",
  'x-content-type-options': 'nosniff', 'referrer-policy': 'no-referrer', 'cache-control': 'no-store', 'x-frame-options': 'DENY',
};

/** A broker client backed by the owner's saved sign-in, or null when not signed in. */
export function brokerFromSecrets({ secrets, fetchImpl = fetch, now = () => Date.now() / 1000 }) {
  const oauth = secrets.get(OAUTH_KEY);
  if (!oauth?.meta || !oauth?.client || !secrets.get(TOKENS_KEY)) return null;
  return createBrokerClient({ meta: oauth.meta, client: oauth.client, tokens: () => secrets.get(TOKENS_KEY), saveTokens: t => secrets.set(TOKENS_KEY, t), fetchImpl, now });
}

export function createDeskServer({ store, secrets, port = DEFAULT_PORT, mcpUrl = ROBINHOOD_MCP_URL, fetchImpl = fetch, now = () => Date.now() / 1000, token = randomBytes(24).toString('hex'),
  home = null, services = home ? () => stackStatus({ home }) : null }) {
  const origin = `http://127.0.0.1:${port}`;
  const redirectUri = `${origin}/oauth/callback`;
  const allowedHosts = new Set([`127.0.0.1:${port}`, `localhost:${port}`]);
  const allowedOrigins = new Set([origin, `http://localhost:${port}`]);
  const pendingAuth = new Map();
  // One policy object for the server's life (previews live in it); its broker follows the current sign-in.
  const broker = {
    async call(tool, args) { const b = brokerFromSecrets({ secrets, fetchImpl, now }); if (!b) throw new Error('Robinhood is not connected'); return b.call(tool, args); },
    async listTools() { const b = brokerFromSecrets({ secrets, fetchImpl, now }); if (!b) throw new Error('Robinhood is not connected'); return b.listTools(); },
  };
  const connections = createConnections(store, { broker, now });
  const council = () => createCouncil(store, { eligibility: store.getState('council_eligibility', { jurisdiction: null, status: 'unknown' }) });
  const tokenOk = value => typeof value === 'string' && value.length === token.length && timingSafeEqual(Buffer.from(value), Buffer.from(token));

  function view() {
    const s = connections.state();
    const robinhood = s.robinhood ? { connected_at: s.robinhood.connected_at, verified_at: s.robinhood.verified_at, tool_count: s.robinhood.tool_count,
      missing: s.robinhood.missing ?? [], approvals: s.robinhood.approvals ?? null } : null;
    const wallet = s.wallet ? { address: s.wallet.address, level: s.wallet.level, verified_at: s.wallet.verified_at, pending_message: s.wallet.challenge?.message ?? null } : null;
    const calls = council().history().filter(c => c.owner_action === 'accepted' && !c.closed_at)
      .map(c => ({ id: c.id, symbol: c.symbol, side: c.side, thesis: c.thesis, entry_price: c.entry_price, source: c.source }));
    return { level: s.level, levels: connections.levels, level_tools: LEVEL_TOOLS, signed_in: Boolean(secrets.get(TOKENS_KEY)), robinhood, wallet,
      limits: s.limits, breaches: s.breaches ?? [], calls, stagings: connections.stagings().slice(0, 20), receipts: connections.receipts(25), redirect_uri: redirectUri };
  }

  async function startSignIn() {
    const meta = await discover({ mcpUrl, fetchImpl });
    let saved = secrets.get(OAUTH_KEY);
    if (!saved?.client || saved.client.redirect_uri !== redirectUri || saved.meta?.issuer !== meta.issuer) {
      saved = { meta, client: await register({ meta, redirectUri, fetchImpl }) };
    } else saved = { ...saved, meta };
    secrets.set(OAUTH_KEY, saved);
    const { verifier, challenge } = pkcePair();
    const state = randomBytes(16).toString('hex');
    pendingAuth.set(state, { verifier, expires_at: now() + 600 });
    return { url: authorizeUrl({ meta, clientId: saved.client.client_id, redirectUri, challenge, state }) };
  }

  async function finishSignIn(params) {
    const pending = pendingAuth.get(params.get('state') ?? '');
    pendingAuth.delete(params.get('state') ?? '');
    if (!pending || now() > pending.expires_at) throw new Error('this sign-in link is unknown or expired; start again from Market Desk');
    if (params.get('error')) throw new Error(`Robinhood did not connect: ${params.get('error_description') || params.get('error')}`);
    const { meta, client } = secrets.get(OAUTH_KEY) ?? {};
    const tokens = await exchangeCode({ meta, clientId: client.client_id, redirectUri, code: params.get('code'), verifier: pending.verifier, fetchImpl, now });
    secrets.set(TOKENS_KEY, tokens);
    const s = connections.state();
    s.robinhood = { ...(s.robinhood ?? {}), connected_at: now() };
    store.setState('desk_connections', s);
    return connections.verify();
  }

  const routes = {
    'GET /api/state': async () => view(),
    // The whole stack at a glance: what runs, whether it answers, and the one /mcp agents use. No secrets, no logs.
    'GET /api/services': async () => {
      if (!services) return { services: null };
      const s = await services();
      return { services: Object.fromEntries(Object.entries(s).map(([k, v]) => [k, { title: v.title, url: v.url, mcp: v.mcp, healthy: v.healthy,
        running: Boolean(v.pid || v.elsewhere.length), missing: v.missing }])) };
    },
    'POST /api/robinhood/start': async () => startSignIn(),
    'POST /api/robinhood/verify': async () => connections.verify(),
    'POST /api/robinhood/approvals': async () => ({ approvals_on: await connections.approvalsCheck() }),
    'POST /api/robinhood/disconnect': async () => {
      secrets.delete(TOKENS_KEY); secrets.delete(OAUTH_KEY); connections.disconnect();
      return { done: true, also: 'To remove access on Robinhood’s side too, open the Robinhood app → your MCP account → your agent, and disconnect it.' };
    },
    'POST /api/level': async b => connections.setLevel(b.level),
    'POST /api/limits': async b => connections.setLimits({ max_order_usd: Number(b.max_order_usd), max_daily_staged_usd: Number(b.max_daily_staged_usd) }),
    'POST /api/stage/preview': async b => connections.preview({ call: council().get(Number(b.call_id)), quantity: Number(b.quantity), limitPrice: Number(b.limit_price) }),
    'POST /api/stage/confirm': async b => connections.stage(String(b.preview_id ?? '')),
    'POST /api/wallet/watch': async b => connections.watchWallet(b.address),
    'POST /api/wallet/challenge': async () => connections.walletChallenge(),
    'POST /api/wallet/verify': async b => connections.verifyWallet(b.signature),
    'POST /api/wallet/forget': async () => connections.forgetWallet(),
  };

  const send = (res, status, body, type = 'application/json; charset=utf-8') => {
    res.writeHead(status, { ...SECURITY_HEADERS, 'content-type': type });
    res.end(type.startsWith('application/json') ? JSON.stringify(body) : body);
  };
  const page = (title, text) => `<!doctype html><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>${title}</title>`
    + `<link rel="stylesheet" href="/connect.css"><main class="done"><h1>${title}</h1><p class="sub">${text.replace(/[<>&]/g, c => ({ '<': '&lt;', '>': '&gt;', '&': '&amp;' }[c]))}</p>`
    + '<a class="cta" href="/">Back to Market Desk</a></main>';

  const server = createServer(async (req, res) => {
    try {
      if (!allowedHosts.has(req.headers.host ?? '')) return send(res, 421, { error: 'wrong host' });
      const url = new URL(req.url, origin);
      if (req.method === 'GET' && STATIC[url.pathname]) {
        const [file, type] = STATIC[url.pathname];
        return send(res, 200, readFileSync(join(ROOT, file), 'utf8'), type);
      }
      if (req.method === 'GET' && url.pathname === '/oauth/callback') {
        try { await finishSignIn(url.searchParams); return send(res, 200, page('Robinhood connected', 'You can close this tab and go back to Market Desk.'), 'text/html; charset=utf-8'); }
        catch (failure) { return send(res, 400, page('Not connected', failure.message), 'text/html; charset=utf-8'); }
      }
      const route = routes[`${req.method} ${url.pathname}`];
      if (!route) return send(res, 404, { error: 'not found' });
      if (!tokenOk(req.headers['x-desk-token'])) return send(res, 401, { error: 'missing or wrong desk token; open the link ./desk ui printed' });
      if (req.headers.origin && !allowedOrigins.has(req.headers.origin)) return send(res, 403, { error: 'origin not allowed' });
      let body = {};
      if (req.method === 'POST') {
        if (!(req.headers['content-type'] ?? '').startsWith('application/json')) return send(res, 415, { error: 'send JSON' });
        const chunks = []; let size = 0;
        for await (const chunk of req) { size += chunk.length; if (size > 16_384) return send(res, 413, { error: 'body too large' }); chunks.push(chunk); }
        body = chunks.length ? JSON.parse(Buffer.concat(chunks).toString('utf8')) : {};
      }
      return send(res, 200, await route(body));
    } catch (failure) {
      return send(res, 400, { error: String(failure.message ?? failure) });
    }
  });

  return {
    server, token, origin, redirectUri, connections,
    url: `${origin}/?t=${token}`,
    listen: () => new Promise((resolve, reject) => { server.once('error', reject); server.listen(port, '127.0.0.1', () => resolve()); }),
    close: () => new Promise(resolve => server.close(() => resolve())),
  };
}
