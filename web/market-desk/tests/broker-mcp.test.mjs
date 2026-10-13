import assert from 'node:assert/strict';
import { discover, register, authorizeUrl, exchangeCode, pkcePair, createBrokerClient, readRpc } from '../broker-mcp.mjs';
import { startFakeRobinhood } from './fake-robinhood.mjs';

const redirectUri = 'http://127.0.0.1:59999/oauth/callback';

async function signIn(rh) {
  const meta = await discover({ mcpUrl: rh.mcpUrl });
  const client = await register({ meta, redirectUri });
  const { verifier, challenge } = pkcePair();
  const consent = await fetch(authorizeUrl({ meta, clientId: client.client_id, redirectUri, challenge, state: 'st-1' }), { redirect: 'manual' });
  const back = new URL(consent.headers.get('location'));
  assert.equal(back.searchParams.get('state'), 'st-1', 'state comes back unchanged');
  return { meta, client, code: back.searchParams.get('code'), verifier };
}

const rh = await startFakeRobinhood();
try {
  // Discovery follows the 401 challenge to the authorization server; sign-in needs the matching PKCE verifier.
  {
    const { meta, client, code, verifier } = await signIn(rh);
    assert.equal(meta.authorization_endpoint, `${rh.origin}/auth/authorize`);
    assert.equal(meta.resource, rh.mcpUrl);
    assert.deepEqual(meta.scopes, ['internal']);
    await assert.rejects(exchangeCode({ meta, clientId: client.client_id, redirectUri, code, verifier: 'wrong-verifier' }), /invalid_grant/);
    const again = await signIn(rh);
    const tokens = await exchangeCode({ meta: again.meta, clientId: again.client.client_id, redirectUri, code: again.code, verifier: again.verifier });
    assert.match(tokens.access_token, /^at-/);
    await assert.rejects(exchangeCode({ meta: again.meta, clientId: again.client.client_id, redirectUri, code: again.code, verifier: again.verifier }), /invalid_grant/, 'codes are single-use');

    // The client opens a session, lists tools, calls them, and parses text content as JSON.
    let saved = tokens;
    const broker = createBrokerClient({ meta, client: again.client, tokens: () => saved, saveTokens: t => { saved = t; } });
    assert.ok((await broker.listTools()).some(t => t.name === 'place_equity_order'));
    assert.equal((await broker.call('get_equity_positions')).results[0].symbol, 'NVDA');

    // A revoked access token is refreshed once and the call retried.
    rh.knobs.fail401Once = true;
    const before = saved.access_token;
    assert.equal((await broker.call('get_trade_approval_setting')).trade_approvals_enabled, true);
    assert.notEqual(saved.access_token, before, 'new tokens were saved');

    // SSE replies are read too.
    rh.knobs.sse = true;
    assert.equal((await broker.call('get_equity_positions')).results[0].quantity, '3');
    rh.knobs.sse = false;

    // No sign-in, no call.
    const signedOut = createBrokerClient({ meta, client: again.client, tokens: () => null, saveTokens: () => {} });
    await assert.rejects(signedOut.call('get_portfolio'), /not signed in to Robinhood/);
  }

  // Resource metadata from another origin is refused (it could point sign-in anywhere).
  {
    const fetchImpl = async url => {
      if (String(url).endsWith('/mcp')) return new Response('', { status: 401, headers: { 'www-authenticate': 'Bearer resource_metadata="https://evil.example/.well-known/x"' } });
      throw new Error('should not be fetched');
    };
    await assert.rejects(discover({ mcpUrl: 'https://agent.example/mcp', fetchImpl }), /another origin/);
  }

  // readRpc picks the reply with the right id out of an event stream.
  {
    const body = 'event: message\ndata: {"jsonrpc":"2.0","method":"notifications/progress"}\n\nevent: message\ndata: {"jsonrpc":"2.0","id":7,"result":{"ok":true}}\n\n';
    const reply = await readRpc(new Response(body, { headers: { 'content-type': 'text/event-stream' } }), 7);
    assert.deepEqual(reply.result, { ok: true });
  }
} finally {
  await rh.close();
}
console.log('broker mcp tests passed');
