// Client for Robinhood's trading MCP (https://agent.robinhood.com/mcp/trading), used only by the desk's own code, never
// by an agent. It covers OAuth 2.1 sign-in for a localhost client: protected-resource discovery (RFC 9728),
// authorization-server metadata (RFC 8414), dynamic client registration (RFC 7591), PKCE S256 and refresh tokens. It
// also covers the MCP Streamable HTTP calls (initialize, tools/list, tools/call; JSON or SSE replies). Which tools may
// be called is decided by desk-connect.mjs, not here.
import { createHash, randomBytes } from 'node:crypto';

export const ROBINHOOD_MCP_URL = 'https://agent.robinhood.com/mcp/trading';
export const MCP_PROTOCOL_VERSION = '2025-06-18';
const b64url = buf => Buffer.from(buf).toString('base64url');

export function pkcePair() {
  const verifier = b64url(randomBytes(32));
  return { verifier, challenge: b64url(createHash('sha256').update(verifier).digest()) };
}

async function json(response, what) {
  const text = await response.text();
  if (!response.ok) throw new Error(`${what}: HTTP ${response.status} ${text.slice(0, 200)}`);
  try { return JSON.parse(text); } catch { throw new Error(`${what}: invalid JSON`); }
}

/** Finds the authorization server for the MCP resource, from the 401 challenge or the well-known location. */
export async function discover({ mcpUrl = ROBINHOOD_MCP_URL, fetchImpl = fetch }) {
  const probe = await fetchImpl(mcpUrl, { method: 'POST', headers: { 'content-type': 'application/json', accept: 'application/json, text/event-stream' },
    body: JSON.stringify({ jsonrpc: '2.0', id: 0, method: 'initialize', params: { protocolVersion: MCP_PROTOCOL_VERSION, capabilities: {}, clientInfo: { name: 'market-desk', version: '1' } } }) });
  await probe.text();
  const challenge = probe.headers.get('www-authenticate') || '';
  const u = new URL(mcpUrl);
  const metadataUrl = /resource_metadata="([^"]+)"/.exec(challenge)?.[1] ?? `${u.origin}/.well-known/oauth-protected-resource${u.pathname}`;
  if (new URL(metadataUrl).origin !== u.origin) throw new Error(`resource metadata on another origin (${metadataUrl}); refusing`);
  const resource = await json(await fetchImpl(metadataUrl), 'protected-resource metadata');
  const issuer = resource.authorization_servers?.[0];
  if (!issuer || !/^https?:\/\//.test(issuer)) throw new Error('protected-resource metadata names no authorization server');
  const iu = new URL(issuer);
  const candidates = [`${iu.origin}/.well-known/oauth-authorization-server${iu.pathname === '/' ? '' : iu.pathname}`, `${iu.origin}/.well-known/openid-configuration${iu.pathname === '/' ? '' : iu.pathname}`];
  let as = null, lastError = null;
  for (const url of candidates) {
    try { as = await json(await fetchImpl(url), 'authorization-server metadata'); break; } catch (failure) { lastError = failure; }
  }
  if (!as) throw lastError;
  for (const key of ['authorization_endpoint', 'token_endpoint']) if (!as[key]) throw new Error(`authorization server metadata lacks ${key}`);
  if (as.code_challenge_methods_supported && !as.code_challenge_methods_supported.includes('S256')) throw new Error('authorization server does not support PKCE S256');
  return { mcp_url: mcpUrl, resource: resource.resource ?? mcpUrl, issuer, scopes: resource.scopes_supported ?? as.scopes_supported ?? [],
    authorization_endpoint: as.authorization_endpoint, token_endpoint: as.token_endpoint, registration_endpoint: as.registration_endpoint ?? null };
}

/** Registers this desk as a public localhost client. Returns the client id. */
export async function register({ meta, redirectUri, fetchImpl = fetch }) {
  if (!meta.registration_endpoint) throw new Error('the authorization server offers no dynamic registration');
  const reply = await json(await fetchImpl(meta.registration_endpoint, { method: 'POST', headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ client_name: 'Market Desk (local)', redirect_uris: [redirectUri], grant_types: ['authorization_code', 'refresh_token'],
      response_types: ['code'], token_endpoint_auth_method: 'none' }) }), 'client registration');
  if (!reply.client_id) throw new Error('client registration returned no client_id');
  return { client_id: reply.client_id, redirect_uri: redirectUri, registered_at: Date.now() / 1000 };
}

export function authorizeUrl({ meta, clientId, redirectUri, challenge, state }) {
  const url = new URL(meta.authorization_endpoint);
  const params = { response_type: 'code', client_id: clientId, redirect_uri: redirectUri, code_challenge: challenge, code_challenge_method: 'S256',
    state, resource: meta.resource, ...(meta.scopes.length ? { scope: meta.scopes.join(' ') } : {}) };
  for (const [k, v] of Object.entries(params)) url.searchParams.set(k, v);
  return url.toString();
}

async function tokenRequest({ meta, body, fetchImpl, now }) {
  const reply = await json(await fetchImpl(meta.token_endpoint, { method: 'POST', headers: { 'content-type': 'application/x-www-form-urlencoded', accept: 'application/json' },
    body: new URLSearchParams(body).toString() }), 'token request');
  if (!reply.access_token) throw new Error('token response has no access_token');
  return { access_token: reply.access_token, refresh_token: reply.refresh_token ?? body.refresh_token ?? null,
    expires_at: reply.expires_in ? now() + Number(reply.expires_in) : null, token_type: reply.token_type ?? 'Bearer' };
}

export const exchangeCode = ({ meta, clientId, redirectUri, code, verifier, fetchImpl = fetch, now = () => Date.now() / 1000 }) =>
  tokenRequest({ meta, fetchImpl, now, body: { grant_type: 'authorization_code', code, redirect_uri: redirectUri, client_id: clientId, code_verifier: verifier, resource: meta.resource } });

export const refreshTokens = ({ meta, clientId, refreshToken, fetchImpl = fetch, now = () => Date.now() / 1000 }) =>
  tokenRequest({ meta, fetchImpl, now, body: { grant_type: 'refresh_token', refresh_token: refreshToken, client_id: clientId, resource: meta.resource } });

/** Reads a JSON-RPC reply from a JSON or text/event-stream body. */
export async function readRpc(response, id) {
  const type = response.headers.get('content-type') || '';
  const body = await response.text();
  if (!type.includes('text/event-stream')) return body ? JSON.parse(body) : null;
  for (const event of body.split(/\r?\n\r?\n/)) {
    const data = event.split(/\r?\n/).filter(l => l.startsWith('data:')).map(l => l.slice(5).trimStart()).join('\n');
    if (!data) continue;
    const message = JSON.parse(data);
    if (message.id === id) return message;
  }
  throw new Error('event stream ended without a reply');
}

/**
 * An MCP session for one signed-in owner. `tokens()` and `saveTokens()` read and write the sign-in; an expired or
 * rejected access token is refreshed once. Tool results come back as structured content when present, else parsed text.
 */
export function createBrokerClient({ meta, client, tokens, saveTokens, fetchImpl = fetch, now = () => Date.now() / 1000 }) {
  let session = null, nextId = 1;
  async function bearer(force = false) {
    let t = tokens();
    if (!t) throw new Error('not signed in to Robinhood');
    if (force || (t.expires_at && t.expires_at - 60 < now())) {
      if (!t.refresh_token) throw new Error('the Robinhood sign-in expired; sign in again');
      t = await refreshTokens({ meta, clientId: client.client_id, refreshToken: t.refresh_token, fetchImpl, now });
      saveTokens(t);
    }
    return t.access_token;
  }
  async function post(message, { retry = true } = {}) {
    const headers = { 'content-type': 'application/json', accept: 'application/json, text/event-stream', authorization: `Bearer ${await bearer()}`,
      'mcp-protocol-version': MCP_PROTOCOL_VERSION, ...(session ? { 'mcp-session-id': session } : {}) };
    const response = await fetchImpl(meta.mcp_url, { method: 'POST', headers, body: JSON.stringify(message) });
    if (response.status === 401 && retry) { await response.text(); await bearer(true); return post(message, { retry: false }); }
    if (response.status === 404 && session && retry) { await response.text(); session = null; await open(); return post(message, { retry: false }); }
    if (!response.ok && response.status !== 202) throw new Error(`Robinhood MCP: HTTP ${response.status} ${(await response.text()).slice(0, 200)}`);
    const sid = response.headers.get('mcp-session-id');
    if (sid) session = sid;
    return message.id === undefined ? (await response.text(), null) : readRpc(response, message.id);
  }
  async function open() {
    const id = nextId++;
    const reply = await post({ jsonrpc: '2.0', id, method: 'initialize', params: { protocolVersion: MCP_PROTOCOL_VERSION, capabilities: {}, clientInfo: { name: 'market-desk', version: '1' } } });
    if (reply?.error) throw new Error(`Robinhood MCP initialize: ${reply.error.message}`);
    await post({ jsonrpc: '2.0', method: 'notifications/initialized' });
    return reply.result;
  }
  async function rpc(method, params) {
    if (!session) await open();
    const id = nextId++;
    const reply = await post({ jsonrpc: '2.0', id, method, params });
    if (reply?.error) throw new Error(`Robinhood MCP ${method}: ${reply.error.message}`);
    return reply.result;
  }
  return {
    async listTools() { return (await rpc('tools/list', {})).tools ?? []; },
    async call(name, args = {}) {
      const result = await rpc('tools/call', { name, arguments: args });
      if (result.isError) throw new Error(`${name}: ${(result.content ?? []).map(c => c.text).join(' ').slice(0, 300) || 'tool error'}`);
      if (result.structuredContent !== undefined) return result.structuredContent;
      const text = (result.content ?? []).filter(c => c.type === 'text').map(c => c.text).join('');
      try { return JSON.parse(text); } catch { return { text }; }
    },
  };
}
