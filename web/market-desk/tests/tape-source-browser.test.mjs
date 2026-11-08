import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { chromium, launchOptions } from './playwright-env.mjs';

const root = new URL('../', import.meta.url);
const names = ['status', 'overview', 'tape', 'closed', 'traders', 'tokens', 'flow', 'radar'];
const data = Object.fromEntries(await Promise.all(names.map(async (name) => [name, JSON.parse(await readFile(new URL(`data/${name}.json`, root)))])));
const now = Math.floor(Date.now() / 1000);
const base = { ...data.tape[0], ts: now, flags: [], new_position: 0, is_stock: 0 };
data.status = { ...data.status, reference_tape_available: true, snapshot_ts: now, datasets: { analytics: 'snapshot', tape: 'snapshot', chain_head: 'unavailable' } };
data.tape = [{ ...base, symbol: 'LOCAL', usd: 2000 }];
const referenceRows = [
  { ...base, id: 'rhtrenches:1', origin: 'rhtrenches-public', symbol: 'REFBUY', side: 'buy', usd: 1250, mcap: 2500000, flags: ['few sellers'], provider_labels: ['few sellers', 'pool 2m old'] },
  { ...base, id: 'rhtrenches:2', origin: 'rhtrenches-public', symbol: 'REFSELL', side: 'sell', usd: 500, mcap: null },
  { ...base, id: 'rhtrenches:3', origin: 'rhtrenches-public', symbol: 'UNKNOWNUSD', side: 'buy', usd: null, mcap: null },
];
const signalToken = '0x' + '8'.repeat(40);
data.tokens = [{ token: signalToken, symbol: 'OLDTOKEN', buyers: 4, holders: 2, usd_in: 50, usd_out: 10, net_usd: 40 }, { token: '0x' + '9'.repeat(40), symbol: 'OLDTOKEN', buyers: 1, holders: 1, usd_in: 10, usd_out: 0, net_usd: 10 }];
const providerTokens = [{ token: signalToken, symbol: 'UPSTREAM', buyers: 7, holders: 3, usd_in: 555, usd_out: 20, net_usd: 535 }, { token: '0x' + '9'.repeat(40), symbol: 'UPSTREAM', buyers: 1, holders: null, usd_in: null, usd_out: null, net_usd: null }].map(row => ({ ...row, origin: 'rhtrenches-public' }));
const tokenSignals = [{ token: signalToken, flags: ['pool drained', 'potential honeypot'], origin: 'rhtrenches-public', source: 'https://rhtrenches.com/api/tokens', fetched_at: now }];
let fail = false, requests = 0;
const browser = await chromium.launch(launchOptions({ headless: true }));
try {
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  const errors = [];
  let stream;
  let onConnected;
  let connected = new Promise((resolve) => { onConnected = resolve; });
  await page.routeWebSocket('**/ws', (socket) => { stream = socket; onConnected(); });
  page.on('pageerror', (error) => errors.push(error.message));
  await page.addInitScript(() => Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText: async (text) => { window.copiedContract = text; } } }));
  await page.route('**/*', async (route) => {
    const url = new URL(route.request().url());
    if (url.host !== 'source.test') return route.abort();
    if (url.pathname === '/api/reference-tape') {
      requests++;
      return route.fulfill({ status: fail ? 503 : 200, json: fail ? { error: 'provider unavailable' } : {
        revision: 1, instance_id: 'before-restart', tape: referenceRows, tokens: providerTokens, token_signals: tokenSignals, token_signals_fetched_at: now, token_signals_stale: false, source: { id: 'rhtrenches-public', name: 'rhtrenches.com', url: 'https://rhtrenches.com' }, provider_status: { wallets: 147 }, fetched_at: now, latest_trade_age_seconds: 5, stale: false, labels_stale: true, labels_error: 'Label refresh unavailable',
      } });
    }
    const api = url.pathname.match(/^\/api\/([a-z]+)$/)?.[1];
    if (api) return route.fulfill({ json: data[api] || [] });
    const path = url.pathname === '/' ? 'index.html' : url.pathname.slice(1);
    if (!['index.html', 'app.js', 'pulse-dashboard.js', 'shell.js', 'tape-labels.js', 'tape-controls.js', 'tape-source.js', 'style.css', 'win98.css'].includes(path)) return route.abort();
    return route.fulfill({ body: await readFile(new URL(path, root)), contentType: path.endsWith('.js') ? 'text/javascript' : path.endsWith('.css') ? 'text/css' : 'text/html' });
  });
  const symbols = () => page.locator('#tape-body .symbol').allTextContents();
  await page.goto('http://source.test/', { waitUntil: 'networkidle' });
  await page.locator('#tape-body .symbol', { hasText: 'REFBUY' }).waitFor();
  assert.equal(await page.locator('#tape-source').inputValue(), 'reference', 'Available public tracked-trader source should be the default');
  assert.deepEqual(await symbols(), ['REFBUY', 'REFSELL', 'UNKNOWNUSD']);
  const signal = page.locator('#tab-panel .token-signals');
  assert.equal(await signal.count(), 1, 'Provider token signals must exist even when the token is absent from the latest tape');
  assert.equal(await signal.innerText(), 'drained honeypot?');
  await signal.focus();
  assert.match(await page.locator('#tape-details').innerText(), /rhtrenches.com\/api\/tokens/);
  assert.equal(await page.locator('#tab-panel tr').filter({ hasText: 'OLDTOKEN' }).count(), 0, 'Reference selection displays provider token membership');
  assert.match(await page.locator('#tab-panel tr').filter({ hasText: 'UPSTREAM' }).first().innerText(), /\$555/, 'Reference metrics belong to the provider');
  assert.match(await page.locator('#tab-note').innerText(), /rhtrenches.com.*token.*fetched/i);
  assert.doesNotMatch(await page.locator('#tab-note').innerText(), /rebuilt|captured snapshot/i);
  assert.equal(await page.locator('#tab-panel tr').filter({ hasText: 'UPSTREAM' }).nth(1).locator('td').nth(4).innerText(), '—', 'Unknown provider spend stays a dash');
  assert.match(await page.locator('#tape-source-note').innerText(), /147 tracked wallets/);
  assert.match(await page.locator('#tape-source-note').innerText(), /labels stale.*Label refresh unavailable/);
  assert.equal(await page.locator('#tape-body .tape-tags').first().innerText(), 'few sellers pool 2m', 'Separate label updates must be merged without duplicate labels');
  assert.doesNotMatch(await page.locator('#session').innerText(), /session \$/i, 'Local session counters must not be presented as reference trades');
  await page.locator('#tape-side').selectOption('sell'); assert.deepEqual(await symbols(), ['REFSELL']);
  await page.locator('#tape-side').selectOption('all');
  await page.locator('#tape-mcap').fill('2.5m'); assert.deepEqual(await symbols(), ['REFBUY'], 'Unknown cap fails a minimum cap filter');
  await page.locator('#tape-mcap').fill('');
  await page.locator('#tape-max').fill('900'); assert.deepEqual(await symbols(), ['REFSELL', 'UNKNOWNUSD']);
  await page.locator('#tape-min').fill('1k'); assert.equal(await page.locator('#tape-filter-error').isVisible(), true);
  await page.locator('#tape-max').fill(''); assert.deepEqual(await symbols(), ['REFBUY']);
  await page.locator('#tape-min').fill('');
  await page.locator('#tape-clean').check(); assert.deepEqual(await symbols(), ['REFSELL', 'UNKNOWNUSD'], 'Clean filter follows warning labels without treating unknown USD as fraud');
  await page.locator('#tape-body .contract-copy').first().click();
  assert.equal(await page.evaluate(() => window.copiedContract), base.token);
  await page.locator('#tape-source').selectOption('local'); assert.deepEqual(await symbols(), ['LOCAL']);
  assert.equal(await page.locator('#tab-panel .token-signals').count(), 0, 'Source selection updates signals immediately');
  assert.equal(await page.locator('#tab-panel tr').filter({ hasText: 'UPSTREAM' }).count(), 0);
  assert.match(await page.locator('#tab-panel tr').filter({ hasText: 'OLDTOKEN' }).first().innerText(), /\$50/, 'Switching local restores untouched local metrics');
  const beforeReload = requests;
  connected = new Promise((resolve) => { onConnected = resolve; });
  await page.reload({ waitUntil: 'networkidle' });
  assert.equal(await page.locator('#tape-source').inputValue(), 'local', 'Source preference must survive reload');
  assert.equal(requests, beforeReload, 'Inactive public source should not be polled');
  assert.equal(await page.locator('#tape-clean').isChecked(), true);
  await page.locator('#tape-source').selectOption('reference');
  await page.locator('#tape-body .symbol', { hasText: 'REFSELL' }).waitFor();
  await connected;
  stream.send(JSON.stringify({ type: 'reference-update', data: {
    revision: 3, instance_id: 'before-restart', source: { id: 'rhtrenches-public' }, transport: 'websocket', provider_status: { wallets: 147 }, fetched_at: now,
    tape: [...referenceRows, { ...referenceRows[1], id: 'rhtrenches:4', symbol: 'WSPUSH' }],
    tokens: providerTokens, token_signals: tokenSignals, token_signals_fetched_at: now - 120, token_signals_stale: false,
  } }));
  // Pushed snapshots arrive over the relay; under a loaded test run that takes seconds, and the check is that they arrive.
  await page.locator('#tape-body .symbol', { hasText: 'WSPUSH' }).waitFor({ timeout: 10000 });
  assert.match(await page.locator('#tape-source-note').innerText(), /streaming/);
  assert.equal(await page.locator('#tab-panel .token-signals').innerText(), 'drained honeypot? · stale', 'Aging token assessments are visibly stale even when streaming tape is fresh');
  await page.locator('#tab-panel .token-signals').focus();
  assert.match(await page.locator('#tape-details').innerText(), /Stale assessment; current market state is unknown/);
  assert.match(await page.locator('#tab-note').innerText(), /stale/i);
  await page.locator('#tape-source').selectOption('local');
  const olderResponse = page.waitForResponse('**/api/reference-tape');
  await page.locator('#tape-source').selectOption('reference');
  await olderResponse;
  await page.waitForTimeout(150); // Let the coalesced tape repaint expose any stale HTTP overwrite.
  assert.ok((await symbols()).includes('WSPUSH'), 'An older HTTP revision must not erase a newer pushed reference snapshot');
  stream.send(JSON.stringify({ type: 'reference-update', data: {
    revision: 1, instance_id: 'restarted-server', source: { id: 'rhtrenches-public' }, transport: 'websocket', provider_status: { wallets: 147 }, fetched_at: now,
    tape: [{ ...referenceRows[1], id: 'rhtrenches:5', symbol: 'RESTARTED' }],
  } }));
  await page.locator('#tape-body .symbol', { hasText: 'RESTARTED' }).waitFor({ timeout: 10000 });
  stream.send(JSON.stringify({ type: 'reference-update', data: { revision: 99, instance_id: 'before-restart', source: { id: 'rhtrenches-public' }, tape: referenceRows } }));
  await page.waitForTimeout(150);
  assert.deepEqual(await symbols(), ['RESTARTED'], 'A late report from the retired server instance must stay ignored');
  fail = true;
  await page.reload({ waitUntil: 'networkidle' });
  assert.equal(await page.locator('#tape-source').inputValue(), 'reference');
  assert.deepEqual(await symbols(), [], 'A failed reference request must never silently substitute local trades');
  assert.equal(await page.locator('#tab-panel tbody tr').count(), 0, 'A failed provider token load never substitutes local rows');
  assert.match(await page.locator('#tab-note').innerText(), /unavailable/i);
  assert.match(await page.locator('#tape-source-note').innerText(), /provider unavailable/);
  await page.setViewportSize({ width: 390, height: 844 });
  assert.ok(await page.locator('#tape-source').evaluate((node) => node.getBoundingClientRect().right <= innerWidth));
  assert.deepEqual(errors, []);
  console.log('tape source: source attribution, persistence, outage isolation, exact filters, unknown cap handling and contract copy passed');
} finally { await browser.close(); }
