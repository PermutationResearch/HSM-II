import assert from 'node:assert/strict';
import { request } from 'node:http';
import { createServer as netServer } from 'node:net';
import { openHarnessStore } from '../harness-store.mjs';
import { createCouncil } from '../harness-council.mjs';
import { memorySecretStore } from '../secret-store.mjs';
import { createDeskServer } from '../desk-server.mjs';
import { startFakeRobinhood } from './fake-robinhood.mjs';

const freePort = () => new Promise(resolve => { const s = netServer(); s.listen(0, '127.0.0.1', () => { const { port } = s.address(); s.close(() => resolve(port)); }); });
/** Raw request so tests can send any Host and Origin. */
const raw = (port, { method = 'GET', path = '/', headers = {}, body } = {}) => new Promise((resolve, reject) => {
  const req = request({ host: '127.0.0.1', port, method, path, headers: { host: `127.0.0.1:${port}`, ...headers } }, res => {
    let text = ''; res.on('data', c => { text += c; }); res.on('end', () => resolve({ status: res.statusCode, headers: res.headers, text, json: () => JSON.parse(text) }));
  });
  req.on('error', reject);
  if (body !== undefined) req.write(typeof body === 'string' ? body : JSON.stringify(body));
  req.end();
});

const rh = await startFakeRobinhood();
const port = await freePort();
const store = openHarnessStore(':memory:');
store.setState('council_eligibility', { jurisdiction: 'CA', status: 'confirmed' });
const secrets = memorySecretStore();
const desk = createDeskServer({ store, secrets, port, mcpUrl: rh.mcpUrl });
await desk.listen();
const api = (path, body) => raw(port, { method: body === undefined ? 'GET' : 'POST', path, body,
  headers: { 'x-desk-token': desk.token, ...(body === undefined ? {} : { 'content-type': 'application/json' }) } });

try {
  // The page loads with strict headers; the API needs this launch's token, the right Host, and a local Origin.
  {
    const page = await raw(port);
    assert.equal(page.status, 200);
    assert.match(page.text, /Sign in with Robinhood/);
    assert.match(page.headers['content-security-policy'], /default-src 'self'.*frame-ancestors 'none'/);
    assert.equal(page.headers['x-frame-options'], 'DENY');
    assert.equal((await raw(port, { path: '/connect.js' })).headers['content-type'], 'text/javascript; charset=utf-8');
    assert.equal((await raw(port, { path: '/api/state' })).status, 401, 'no token');
    assert.equal((await raw(port, { path: '/api/state', headers: { 'x-desk-token': 'f'.repeat(48) } })).status, 401, 'wrong token');
    assert.equal((await raw(port, { path: '/api/state', headers: { host: 'evil.example', 'x-desk-token': desk.token } })).status, 421, 'DNS-rebinding host');
    assert.equal((await raw(port, { method: 'POST', path: '/api/level', body: { level: 0 }, headers: { 'x-desk-token': desk.token, origin: 'https://evil.example', 'content-type': 'application/json' } })).status, 403);
    assert.equal((await raw(port, { method: 'POST', path: '/api/level', body: 'level=0', headers: { 'x-desk-token': desk.token, 'content-type': 'application/x-www-form-urlencoded' } })).status, 415);
    assert.equal((await api('/api/state')).json().level, 0);
  }

  // Sign-in: start, Robinhood consent redirects to our callback, which exchanges the code and verifies.
  let callback;
  {
    const { url } = (await api('/api/robinhood/start', {})).json();
    assert.ok(url.startsWith(`${rh.origin}/auth/authorize?`));
    assert.equal(new URL(url).searchParams.get('redirect_uri'), `http://127.0.0.1:${port}/oauth/callback`);
    const consent = await fetch(url, { redirect: 'manual' });
    callback = new URL(consent.headers.get('location'));
    const back = await raw(port, { path: `${callback.pathname}${callback.search}` });
    assert.equal(back.status, 200);
    assert.match(back.text, /Robinhood connected/);
    const s = (await api('/api/state')).json();
    assert.equal(s.signed_in, true);
    assert.ok(s.robinhood.verified_at);
    assert.equal(s.robinhood.approvals.on, true);
    assert.equal(JSON.stringify(s).includes('at-'), false, 'tokens never reach the page');
    const replay = await raw(port, { path: `${callback.pathname}${callback.search}` });
    assert.equal(replay.status, 400, 'a callback state is single-use');
    assert.match(replay.text, /unknown or expired/);
  }

  // Level 3 and a staged order, end to end, through the real client and the fake Robinhood.
  {
    assert.equal((await api('/api/level', { level: 3 })).json().level, 3);
    const council = createCouncil(store, { eligibility: { jurisdiction: 'CA', status: 'confirmed' } });
    const call = council.propose({ at: 1, symbol: 'NVDA', signal: 'momentum_6_1', side: 'buy', thesis: 't', falsifier: 'f',
      facts: { quote_fresh: true, pool_health: 'ok', edge_bps: 30, signal_status: 'forward-testing', evidence: [] } });
    council.accept(call.id, { pre_mortem: 'gap down', acked: council.get(call.id).checklist.map(i => i.id), entry_price: 150, at: 2 });
    assert.deepEqual((await api('/api/state')).json().calls.map(c => c.id), [call.id]);
    const preview = (await api('/api/stage/preview', { call_id: call.id, quantity: 2, limit_price: 150 })).json();
    assert.equal(preview.can_stage, true, JSON.stringify(preview));
    const staged = (await api('/api/stage/confirm', { preview_id: preview.preview_id })).json();
    assert.equal(staged.status, 'pending_approval');
    const placed = rh.calls.filter(c => c.name === 'place_equity_order');
    assert.equal(placed.length, 1);
    assert.equal(placed[0].args.account_number, 'ACC-MCP');
    const s = (await api('/api/state')).json();
    assert.equal(s.stagings[0].status, 'pending_approval');
    assert.ok(s.receipts.some(r => r.tool === 'place_equity_order' && r.ok));

    // A tool outside the policy is refused before it reaches Robinhood, whatever the page sends.
    const bad = await api('/api/stage/confirm', { preview_id: 'nope' });
    assert.equal(bad.status, 400);
    assert.equal(rh.calls.filter(c => c.name === 'place_equity_order').length, 1);
  }

  // Disconnect clears the sign-in and drops to level 0.
  {
    const d = (await api('/api/robinhood/disconnect', {})).json();
    assert.match(d.also, /Robinhood app/);
    assert.equal(secrets.get('robinhood-tokens'), null);
    const s = (await api('/api/state')).json();
    assert.equal(s.level, 0);
    assert.equal(s.signed_in, false);
  }
} finally {
  await desk.close();
  await rh.close();
}
console.log('desk server tests passed');
