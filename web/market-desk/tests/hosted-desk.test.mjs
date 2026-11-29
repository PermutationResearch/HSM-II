// Hosted mode's settings and rules (research/hosted-desk.mjs). The desk server wiring is covered by
// research-hosted-desk-integration.test.mjs. Every secret and token here is a made-up test value.
import assert from 'node:assert/strict';
import test from 'node:test';
import {
  HOSTED_PROVIDERS, hostedPage, hostedPathAllowed, hostedProviderEnv, hostedRefusedPost, hostedSecretStore, hostedSettings,
  isOwnerTool, ownerToolNames, scrubHostedEnv, withoutOwnerTools,
} from '../research/hosted-desk.mjs';

const SECRET = 'gateway-secret-not-real-0123456789abcdef';
const ENV = {
  RESEARCH_HOSTED: '1',
  RESEARCH_GATEWAY_SECRET: SECRET,
  RESEARCH_DESK_TOKEN: 'rdt_desk-token-not-real-0123456789',
  RESEARCH_PUBLIC_ORIGIN: 'https://chat.example.test',
  RESEARCH_MODEL_GATEWAY: 'https://sentinel.example.test/research/model/',
};

test('hosted mode is off unless RESEARCH_HOSTED is 1', () => {
  assert.equal(hostedSettings({}), null);
  assert.equal(hostedSettings({ ...ENV, RESEARCH_HOSTED: 'true' }), null);
});

test('hosted settings are read and checked together', () => {
  const settings = hostedSettings(ENV);
  assert.deepEqual({ ...settings }, {
    secret: SECRET,
    deskToken: ENV.RESEARCH_DESK_TOKEN,
    publicOrigin: 'https://chat.example.test',
    gateway: 'https://sentinel.example.test/research/model',
    listenHost: '0.0.0.0',
  });
  assert.equal(hostedSettings({ ...ENV, RESEARCH_LISTEN_HOST: '127.0.0.1' }).listenHost, '127.0.0.1');
  assert.equal(hostedSettings({ ...ENV, RESEARCH_PUBLIC_ORIGIN: 'http://127.0.0.1:9000' }).publicOrigin, 'http://127.0.0.1:9000');
  // From inside a local container, the developer's own machine has its runtime's name; plain http stays local only.
  assert.equal(hostedSettings({ ...ENV, RESEARCH_MODEL_GATEWAY: 'http://host.docker.internal:8000/research/model' }).gateway, 'http://host.docker.internal:8000/research/model');
  assert.throws(() => hostedSettings({ ...ENV, RESEARCH_MODEL_GATEWAY: 'http://sentinel.example.test/research/model' }), /plain http only to this machine/);
});

test('a hosted desk does not start with any setting wrong, and says every problem at once', () => {
  const error = (() => { try { hostedSettings({ RESEARCH_HOSTED: '1', RESEARCH_OWNER_DESK: '1', ANTHROPIC_API_KEY: 'sk-ant-not-real', RESEARCH_PUBLIC_ORIGIN: 'http://chat.example.test' }); } catch (e) { return e; } })();
  assert.ok(error);
  for (const part of ['RESEARCH_OWNER_DESK', 'RESEARCH_GATEWAY_SECRET', 'RESEARCH_DESK_TOKEN', 'RESEARCH_PUBLIC_ORIGIN', 'RESEARCH_MODEL_GATEWAY', 'unset ANTHROPIC_API_KEY'])
    assert.ok(error.message.includes(part), `names ${part}: ${error.message}`);
  assert.throws(() => hostedSettings({ ...ENV, RESEARCH_GATEWAY_SECRET: 'short' }), /RESEARCH_GATEWAY_SECRET/);
  assert.throws(() => hostedSettings({ ...ENV, RESEARCH_PUBLIC_ORIGIN: 'https://chat.example.test/research' }), /origin only/);
  assert.throws(() => hostedSettings({ ...ENV, XAI_API_KEY: 'xai-not-real' }), /unset XAI_API_KEY/);
});

test('model calls go to the gateway, on the desk token, and the secrets leave the environment', () => {
  const settings = hostedSettings(ENV);
  assert.deepEqual(hostedProviderEnv(settings), {
    RESEARCH_ANTHROPIC_BASE_URL: 'https://sentinel.example.test/research/model/anthropic',
    RESEARCH_GPT_BASE_URL: 'https://sentinel.example.test/research/model/openai',
    RESEARCH_GROK_BASE_URL: 'https://sentinel.example.test/research/model/xai',
  });
  const store = hostedSecretStore(settings);
  assert.equal(store.kind, 'memory');
  for (const name of ['anthropic-api-key', 'gpt-api-key', 'grok-api-key']) assert.deepEqual(store.get(name), { key: ENV.RESEARCH_DESK_TOKEN });
  const env = { ...ENV };
  scrubHostedEnv(env);
  assert.equal(env.RESEARCH_DESK_TOKEN, undefined);
  assert.equal(env.RESEARCH_GATEWAY_SECRET, undefined);
  assert.deepEqual(HOSTED_PROVIDERS, ['anthropic', 'gpt', 'grok']);
});

test('only /<secret>/ reaches a hosted desk, and plan sign-in and key saving are refused', () => {
  const settings = hostedSettings(ENV);
  assert.equal(hostedPathAllowed(`/${SECRET}/`, settings), true);
  assert.equal(hostedPathAllowed(`/${SECRET}/ask`, settings), true);
  assert.equal(hostedPathAllowed(`/${SECRET}`, settings), false);
  assert.equal(hostedPathAllowed(`/${SECRET.slice(0, -1)}x/`, settings), false);
  assert.equal(hostedPathAllowed(`/${SECRET}extra/`, settings), false);
  assert.equal(hostedPathAllowed('/vlab/callback?state=x', settings), false);
  for (const path of ['/sign-in', '/provider-settings', '/provider-settings-clear']) assert.equal(hostedRefusedPost(path), true, path);
  assert.equal(hostedRefusedPost('/ask'), false);
});

test('the owner\'s own tools are left out, and public tools stay', () => {
  for (const name of ['fomo_tape', 'get_swap_quote', 'greeks_live_rfq', 'get_lse_price_history', 'get_daily_crypto_forecast', 'get_thelma_panel', 'get_volatility', 'flow_screen', 'research_pinechart_shadow', 'list_ironflow_datasets'])
    assert.equal(isOwnerTool(name), true, name);
  for (const name of ['get_kalshi_book', 'search_polymarket', 'get_series', 'run_code', 'protocol_state'])
    assert.equal(isOwnerTool(name), false, name);
  assert.ok(ownerToolNames().size >= 20);
  const tools = [{ name: 'get_kalshi_book' }, { name: 'fomo_tape' }, { name: 'get_volatility' }, { name: 'run_code' }];
  const same = withoutOwnerTools(tools);
  assert.equal(same, tools, 'filtered in place, so every view of the list loses them');
  assert.deepEqual(tools.map(t => t.name), ['get_kalshi_book', 'run_code']);
});

test('the hosted page offers only the hosted providers and selects the first', () => {
  const page = '<select><option value="codex">Model A</option><option value="claude">Model B</option><option value="anthropic">Model C</option></select>'
    + '<button type="button" role="option" data-provider="codex" aria-selected="true">Model A <span aria-hidden="true">✓</span></button>'
    + '<button type="button" role="option" data-provider="claude" aria-selected="false">Model B <span aria-hidden="true">✓</span></button>'
    + '<button type="button" role="option" data-provider="anthropic" aria-selected="false">Model C <span aria-hidden="true">✓</span></button>'
    + '<button type="button" role="option" data-provider="gpt" aria-selected="false">Model D <span aria-hidden="true">✓</span></button>';
  const hosted = hostedPage(page);
  assert.equal(/data-provider="(codex|claude)"|value="(codex|claude)"/.test(hosted), false);
  assert.match(hosted, /data-provider="anthropic" aria-selected="true"/);
  assert.match(hosted, /data-provider="gpt" aria-selected="false"/);
  assert.match(hosted, /<option value="anthropic">Model C<\/option>/);
});
