// A local stand-in for Robinhood's trading MCP and its OAuth server, for tests. It enforces PKCE S256, single-use
// codes, refresh tokens, session ids and bearer auth. Knobs: approvals on/off, the state an order reply carries,
// SSE replies, and forcing one 401 to exercise refresh.
import { createServer } from 'node:http';
import { createHash } from 'node:crypto';

export const TOOLS = [
  'get_accounts', 'get_portfolio', 'get_equity_positions', 'get_crypto_positions', 'get_option_positions', 'get_watchlists', 'get_watchlist_items',
  'get_trade_approval_setting', 'get_equity_tradability', 'get_equity_quotes', 'exercise_option', 'place_crypto_order',
].map(name => ({ name, inputSchema: { type: 'object', properties: {} } }));
const ORDER_SCHEMA = { type: 'object', required: ['symbol', 'side', 'quantity', 'type', 'limit_price', 'account_number'],
  properties: { symbol: { type: 'string' }, side: { type: 'string', enum: ['buy', 'sell'] }, quantity: { type: 'number' },
    type: { type: 'string', enum: ['market', 'limit', 'stop_limit'] }, limit_price: { type: 'number' },
    time_in_force: { type: 'string', enum: ['gfd', 'gtc'] }, account_number: { type: 'string' } } };
TOOLS.push({ name: 'review_equity_order', inputSchema: ORDER_SCHEMA }, { name: 'place_equity_order', inputSchema: ORDER_SCHEMA });

export async function startFakeRobinhood(knobs = {}) {
  const k = { approvals: true, placeState: 'pending_approval', sse: false, fail401Once: false, ...knobs };
  const codes = new Map(), clients = new Map(), access = new Set(), refresh = new Set(), sessions = new Set();
  const calls = [];
  let n = 0, origin = '';
  const server = createServer(async (req, res) => {
    const url = new URL(req.url, 'http://x');
    const chunks = []; for await (const c of req) chunks.push(c);
    const raw = Buffer.concat(chunks).toString('utf8');
    const json = (status, body, headers = {}) => { res.writeHead(status, { 'content-type': 'application/json', ...headers }); res.end(JSON.stringify(body)); };

    if (req.method === 'GET' && url.pathname === '/.well-known/oauth-protected-resource/mcp/trading')
      return json(200, { resource: `${origin}/mcp/trading`, authorization_servers: [`${origin}/auth`], scopes_supported: ['internal'] });
    if (req.method === 'GET' && url.pathname === '/.well-known/oauth-authorization-server/auth')
      return json(200, { issuer: `${origin}/auth`, authorization_endpoint: `${origin}/auth/authorize`, token_endpoint: `${origin}/auth/token`,
        registration_endpoint: `${origin}/auth/register`, code_challenge_methods_supported: ['S256'] });
    if (req.method === 'POST' && url.pathname === '/auth/register') {
      const body = JSON.parse(raw);
      const id = `client-${++n}`;
      clients.set(id, body.redirect_uris);
      return json(201, { client_id: id });
    }
    if (req.method === 'GET' && url.pathname === '/auth/authorize') {
      // The owner "consents" by loading this URL; we redirect back with a single-use code.
      const p = url.searchParams;
      if (!clients.get(p.get('client_id'))?.includes(p.get('redirect_uri'))) return json(400, { error: 'invalid_client' });
      if (p.get('code_challenge_method') !== 'S256' || p.get('resource') !== `${origin}/mcp/trading`) return json(400, { error: 'invalid_request' });
      const code = `code-${++n}`;
      codes.set(code, { client: p.get('client_id'), redirect: p.get('redirect_uri'), challenge: p.get('code_challenge') });
      res.writeHead(302, { location: `${p.get('redirect_uri')}?code=${code}&state=${p.get('state')}` });
      return res.end();
    }
    if (req.method === 'POST' && url.pathname === '/auth/token') {
      const p = new URLSearchParams(raw);
      if (p.get('grant_type') === 'authorization_code') {
        const c = codes.get(p.get('code')); codes.delete(p.get('code'));
        const ok = c && c.client === p.get('client_id') && c.redirect === p.get('redirect_uri')
          && createHash('sha256').update(p.get('code_verifier') ?? '').digest('base64url') === c.challenge;
        if (!ok) return json(400, { error: 'invalid_grant' });
      } else if (p.get('grant_type') === 'refresh_token') {
        if (!refresh.has(p.get('refresh_token'))) return json(400, { error: 'invalid_grant' });
      } else return json(400, { error: 'unsupported_grant_type' });
      const at = `at-${++n}`, rt = `rt-${n}`;
      access.add(at); refresh.add(rt);
      return json(200, { access_token: at, refresh_token: rt, token_type: 'Bearer', expires_in: 3600 });
    }
    if (url.pathname === '/mcp/trading' && req.method === 'POST') {
      const bearer = (req.headers.authorization ?? '').replace(/^Bearer /, '');
      if (k.fail401Once && access.has(bearer)) { k.fail401Once = false; access.delete(bearer); } // the token is revoked server-side once
      if (!access.has(bearer)) {
        res.writeHead(401, { 'www-authenticate': `Bearer resource_metadata="${origin}/.well-known/oauth-protected-resource/mcp/trading"` });
        return res.end();
      }
      const msg = JSON.parse(raw);
      if (msg.id === undefined) { res.writeHead(202); return res.end(); }
      if (msg.method !== 'initialize' && !sessions.has(req.headers['mcp-session-id'])) return json(404, { error: 'unknown session' });
      let result;
      if (msg.method === 'initialize') {
        const sid = `s-${++n}`; sessions.add(sid);
        return json(200, { jsonrpc: '2.0', id: msg.id, result: { protocolVersion: '2025-06-18', capabilities: { tools: {} }, serverInfo: { name: 'fake-rh', version: '1' } } }, { 'mcp-session-id': sid });
      }
      if (msg.method === 'tools/list') result = { tools: TOOLS };
      else if (msg.method === 'tools/call') {
        const { name, arguments: args } = msg.params;
        calls.push({ name, args });
        const replies = {
          get_equity_positions: { results: [{ symbol: 'NVDA', quantity: '3', market_value: '540.00', account_number: 'ACC-MAIN' }] },
          get_trade_approval_setting: { trade_approvals_enabled: k.approvals },
          get_accounts: { results: [{ account_number: 'ACC-MAIN', type: 'individual' }, { account_number: 'ACC-MCP', nickname: 'MCP account' }] },
          review_equity_order: { review: { estimated_cost: (args?.quantity ?? 0) * (args?.limit_price ?? 0), warnings: [] } },
          place_equity_order: { order: { id: `ord-${++n}`, state: k.placeState } },
        };
        result = { content: [{ type: 'text', text: JSON.stringify(replies[name] ?? {}) }], isError: false };
      } else return json(200, { jsonrpc: '2.0', id: msg.id, error: { code: -32601, message: 'no method' } });
      const reply = { jsonrpc: '2.0', id: msg.id, result };
      if (k.sse) { res.writeHead(200, { 'content-type': 'text/event-stream' }); return res.end(`event: message\ndata: ${JSON.stringify(reply)}\n\n`); }
      return json(200, reply);
    }
    json(404, { error: 'not found' });
  });
  await new Promise(r => server.listen(0, '127.0.0.1', r));
  origin = `http://127.0.0.1:${server.address().port}`;
  return { origin, mcpUrl: `${origin}/mcp/trading`, knobs: k, calls, close: () => new Promise(r => server.close(r)) };
}
