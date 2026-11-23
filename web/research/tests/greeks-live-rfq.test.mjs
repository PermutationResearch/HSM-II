// Greeks.live RFQ reader (2026-11-09): the gateway takes its own slash-led method names (/public/login,
// /private/inquiries); Deribit's names and slash-less ones answer 10026 "The method is illegal" (checked live). Login
// sends the API key and secret as params, the token goes back as Access-Token and is reused until it expires, a
// rejected token logs in once more, and without a key nothing is sent at all.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createGreeksLiveRfq, GREEKS_LIVE_METHODS } from '../sources/greeks-live-rfq/greeks-live-rfq.mjs';

const ENV = { GREEKS_LIVE_API_KEY: 'k-test', GREEKS_LIVE_API_SECRET: 's-test' };
const INQUIRY = { inquiry_id: 'q1', user_id: '7', user_name: 'COOK', currency: 'BTC', quantity: 25, filled_quantity: 0, direction: 'buy', is_anonymous: false, status: 'active',
  create_timestamp: 1794254000000, expire_timestamp: 1794254200000, legs: [{ instrument: 'BTC-27NOV26-69000-P', size: 1, direction: 'buy' }] };

// A fake gateway that answers like the real one: an unknown method is 10026, a private call without the right token 10004.
function gateway({ token = 'tok-1', rows = [INQUIRY] } = {}) {
  const seen = [];
  const fetchImpl = async (url, init) => {
    const req = JSON.parse(init.body), headers = init.headers;
    seen.push({ url, method: req.method, params: req.params, token: headers['Access-Token'] ?? null, httpMethod: init.method });
    const reply = body => ({ ok: true, status: 200, json: async () => ({ jsonrpc: '2.0', id: req.id, method: req.method, ...body }) });
    if (req.method === '/public/login') return req.params.api_key === 'k-test' && req.params.api_secret === 's-test' && req.params.auth_type === 'api'
      ? reply({ result: { access_token: token, expire_in: 86400, user_id: 'u1' } }) : reply({ code: 10004, message: 'Authentication failed', result: null });
    if (req.method === '/private/inquiries') return headers['Access-Token'] === token ? reply({ result: rows }) : reply({ code: 10004, message: 'Authentication failed', result: null });
    return reply({ code: 10026, message: 'The method is illegal', result: null });
  };
  return { fetchImpl, seen };
}

test('the reader calls the gateway\'s slash-led methods by POST and sends the token as Access-Token', async () => {
  assert.equal(GREEKS_LIVE_METHODS.login, '/public/login');
  assert.equal(GREEKS_LIVE_METHODS.inquiries, '/private/inquiries');
  const g = gateway(), rfq = createGreeksLiveRfq({ fetchImpl: g.fetchImpl, env: ENV });
  assert.equal(rfq.configured, true);
  const rows = await rfq.inquiries({ currency: 'btc' });
  assert.deepEqual(g.seen.map(s => s.method), ['/public/login', '/private/inquiries']);
  assert.ok(g.seen.every(s => s.httpMethod === 'POST' && s.url === 'https://rfq.greeks.live/deribit/api/v2/'));
  assert.equal(g.seen[1].token, 'tok-1');
  assert.deepEqual(g.seen[1].params, { currency: 'BTC' });
  assert.equal(rows[0].inquiry_id, 'q1');
  assert.equal(rows[0].user_name, 'COOK', 'a named (not anonymous) inquiry keeps its name');
  assert.equal(rows[0].legs[0].instrument, 'BTC-27NOV26-69000-P');
});

test('the token is reused until it expires, and a rejected token logs in once more', async () => {
  let t = 0;
  const g = gateway(), rfq = createGreeksLiveRfq({ fetchImpl: g.fetchImpl, env: ENV, now: () => t });
  await rfq.inquiries({});
  await rfq.inquiries({});
  assert.equal(g.seen.filter(s => s.method === '/public/login').length, 1, 'one login serves both reads');
  t = 86400_000;
  await rfq.inquiries({});
  assert.equal(g.seen.filter(s => s.method === '/public/login').length, 2, 'an expired token logs in again');

  // The server revokes the first token: the first private call answers 10004, a fresh login gets tok-2.
  let logins = 0, refused = false;
  const revoking = async (url, init) => {
    const req = JSON.parse(init.body);
    if (req.method === '/public/login') logins++;
    if (req.method === '/private/inquiries' && !refused) { refused = true; return { ok: true, status: 200, json: async () => ({ id: req.id, code: 10004, message: 'Authentication failed', result: null }) }; }
    return gateway({ token: `tok-${logins}` }).fetchImpl(url, init);
  };
  const rows = await createGreeksLiveRfq({ fetchImpl: revoking, env: ENV }).inquiries({});
  assert.equal(logins, 2, 'a refused token logs in once more');
  assert.equal(rows.length, 1);
});

test('gateway errors carry their code; without a key nothing is sent', async () => {
  const bad = createGreeksLiveRfq({ fetchImpl: gateway().fetchImpl, env: { GREEKS_LIVE_API_KEY: 'wrong', GREEKS_LIVE_API_SECRET: 'x' } });
  await assert.rejects(bad.inquiries({}), e => e.code === 10004 && /\/public\/login: 10004 Authentication failed/.test(e.message));
  let sent = 0;
  const none = createGreeksLiveRfq({ fetchImpl: async () => { sent++; }, env: {} });
  assert.equal(none.configured, false);
  await assert.rejects(none.inquiries({}), /GREEKS_LIVE_API_KEY and GREEKS_LIVE_API_SECRET/);
  assert.equal(sent, 0);
  await assert.rejects(createGreeksLiveRfq({ fetchImpl: gateway().fetchImpl, env: ENV }).inquiries({ currency: 'SOL' }), /BTC or ETH/);
});

test('an anonymous inquiry never carries a name', async () => {
  const rfq = createGreeksLiveRfq({ fetchImpl: gateway({ rows: [{ ...INQUIRY, is_anonymous: true }] }).fetchImpl, env: ENV });
  const [row] = await rfq.inquiries({});
  assert.equal(row.anonymous, true);
  assert.equal(row.user_name, null);
});
