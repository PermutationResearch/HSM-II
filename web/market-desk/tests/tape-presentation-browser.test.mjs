import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { chromium, launchOptions } from './playwright-env.mjs';

const root = new URL('../', import.meta.url);
const names = ['status', 'overview', 'tape', 'closed', 'traders', 'tokens', 'flow', 'radar'];
const data = Object.fromEntries(await Promise.all(names.map(async (name) => [name, JSON.parse(await readFile(new URL(`data/${name}.json`, root)))])));
const now = Math.floor(Date.now() / 1000);
data.status = { ...data.status, snapshot_ts: now, datasets: { analytics: 'snapshot', tape: 'snapshot', chain_head: 'unavailable' } };
const base = { ...data.tape[0], ts: now, is_stock: 0, new_position: 0 };
data.tokens = [{ token: base.token, symbol: 'KNOWN', buyers: 17, holders: 12, usd_in: 5000, usd_out: 100, net_usd: 4900,
  first_buyer: null, since_first_buy_pct: null, change24: null, liquidity: null },
{ token: '0x' + '9'.repeat(40), symbol: 'CLEAR', buyers: 3, holders: 2, usd_in: 50, usd_out: 10, net_usd: 40,
  first_buyer: null, since_first_buy_pct: null, change24: null, liquidity: null }];
data.tape = [
  { ...base, id: 'airdrop', symbol: 'AIRDROP', usd: 110.37, origin: 'rhtrenches-public', flags: ['not a real buy (airdropped)', 'pile-in 17'] },
  { ...base, id: 'quiet', symbol: 'QUIET', usd: null, priced: 'derived', origin: 'live-rpc', pool_verified: false, symbol_resolved: false, new_position: 1, flags: ['UNPRICED', 'UNKNOWN TOKEN', 'NATIVE', 'NETTED', 'DUPE SYMBOL'] },
  { ...base, id: 'known', symbol: 'KNOWN', flags: ['potential honeypot', 'pool 3m old', 'spam'] },
  { ...base, id: 'unsupported', symbol: 'UNSUPPORTED', origin: 'live-rpc', flags: ['potential honeypot'], pool_verified: true },
  { ...base, id: 'supported', symbol: 'SUPPORTED', origin: 'live-rpc', pool_verified: true, flags: ['few sellers'], label_evidence: { 'few sellers': { verified: true, note: 'Observed 20 distinct buyers and one seller in the indexed interval.' } } },
  { ...base, id: 'planted', symbol: 'PLANTED', side: 'buy', usd: 50000, origin: 'rhtrenches-public', new_position: 1, flags: ['not a real buy (planted)'] },
  { ...base, id: 'real-sale', symbol: 'REALSALE', side: 'sell', usd: 50000, origin: 'rhtrenches-public', flags: ['spam'] },
  { ...base, id: 'unproved-transfer', symbol: 'UNPROVED', side: 'buy', usd: 50000, origin: 'live-rpc', flags: ['not a real buy (transferred)'] },
];
const browser = await chromium.launch(launchOptions({ headless: true }));
try {
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  const errors = [];
  page.on('pageerror', (error) => errors.push(error.message));
  await page.route('**/*', async (route) => {
    const url = new URL(route.request().url());
    if (url.host !== 'tape.test') return route.abort();
    const api = url.pathname.match(/^\/api\/([a-z]+)$/)?.[1];
    if (api) return route.fulfill({ json: data[api] || [] });
    const path = url.pathname === '/' ? 'index.html' : url.pathname.slice(1);
    if (!['index.html', 'app.js', 'pulse-dashboard.js', 'shell.js', 'tape-labels.js', 'tape-controls.js', 'tape-source.js', 'style.css', 'win98.css'].includes(path)) return route.abort();
    return route.fulfill({ body: await readFile(new URL(path, root)), contentType: path.endsWith('.js') ? 'text/javascript' : path.endsWith('.css') ? 'text/css' : 'text/html' });
  });
  await page.goto('http://tape.test/', { waitUntil: 'networkidle' });
  const listSignal = page.locator('#tab-panel .token-signals');
  assert.equal(await listSignal.innerText(), 'honeypot? few sellers', 'The token list puts the urgent source-backed market signals first');
  await listSignal.focus();
  assert.match(await page.locator('#tape-details').innerText(), /Token-level signals from rows in the active tape source/);
  assert.match(await page.locator('#tape-details').innerText(), /potential honeypot/);
  assert.match(await page.locator('#tape-details').innerText(), /pile-in 17/, 'Secondary token signals remain available in the explanation');
  assert.doesNotMatch(await listSignal.innerText(), /airdrop|plant/i, 'A transaction-only classification cannot label the entire token');
  const clearRow = page.locator('#tab-panel tr').filter({ hasText: 'CLEAR' });
  assert.equal(await clearRow.locator('td').nth(1).innerText(), '—', 'Tokens without supported risk labels stay unclassified');
  const airdrop = page.locator('#tape-body tr').filter({has: page.locator('.symbol', {hasText: /^AIRDROP$/})});
  await airdrop.locator('.tape-tags').focus();
  assert.match(await page.locator('#tape-details').innerText(), /17 tracked wallets.*ten minutes/);
  assert.match(await page.locator('#tape-details').innerText(), /Relay.*who paid/);
  assert.match(await page.locator('#tape-details').innerText(), /not evidence of 17 independent purchases/);
  assert.equal(await airdrop.locator('.tape-tags').getAttribute('title'), null, 'Custom details must not spawn a second native tooltip');
  const planted = page.locator('#tape-body tr').filter({ has: page.locator('.symbol', { hasText: /^PLANTED$/ }) });
  const realSale = page.locator('#tape-body tr').filter({ has: page.locator('.symbol', { hasText: /^REALSALE$/ }) });
  const unproved = page.locator('#tape-body tr').filter({ has: page.locator('.symbol', { hasText: /^UNPROVED$/ }) });
  assert.equal(await planted.locator('.size').evaluate((node) => getComputedStyle(node).fontWeight), '400', 'A provider-classified planted transfer must not receive whale emphasis');
  assert.notEqual(await planted.locator('.size').evaluate((node) => getComputedStyle(node).backgroundColor), await realSale.locator('.size').evaluate((node) => getComputedStyle(node).backgroundColor), 'Real sales retain their size emphasis even when the token has a spam label');
  assert.equal(await realSale.locator('.size').evaluate((node) => getComputedStyle(node).fontWeight), '700');
  assert.equal(await unproved.locator('.size').evaluate((node) => getComputedStyle(node).fontWeight), '700', 'An unsupported local classification must not fade a reported trade');
  assert.doesNotMatch(await planted.innerText(), /FIRST BUY/);
  await planted.locator('.tape-tags').focus();
  assert.match(await page.locator('#tape-details').innerText(), /supplied by that service/);
  const quiet = page.locator('#tape-body tr').filter({ has: page.locator('.symbol', { hasText: /^QUIET$/ }) });
  assert.equal(await quiet.locator('.size').innerText(), '—', 'Unknown USD must be a plain dash, without an estimate tilde');
  assert.doesNotMatch(await quiet.innerText(), /UNPRICED|UNKNOWN TOKEN|PROVISIONAL POOL|NATIVE|NETTED|DUPE SYMBOL|FIRST BUY/, 'Diagnostics and unsupported position claims must not crowd the token column');
  await quiet.locator('.tape-info').focus();
  assert.equal(await page.locator('#tape-details').isVisible(), true, 'Keyboard focus must show provenance immediately');
  assert.match(await page.locator('#tape-details').innerText(), /USD price unavailable/);
  assert.match(await page.locator('#tape-details').innerText(), /pool.*authentication/i);
  await page.keyboard.press('Escape');
  assert.equal(await page.locator('#tape-details').isVisible(), false);
  const known = page.locator('#tape-body tr').filter({ has: page.locator('.symbol', { hasText: /^KNOWN$/ }) });
  assert.equal(await known.locator('.tape-tags').innerText(), 'honeypot? pool 3m', 'Only two compact reference-style tags should be visible');
  await known.locator('.tape-tags').hover();
  assert.match(await page.locator('#tape-details').innerText(), /spam/i, 'The tooltip keeps evidence beyond the two visible labels');
  const unsupported = page.locator('#tape-body tr').filter({ has: page.locator('.symbol', { hasText: /^UNSUPPORTED$/ }) });
  assert.equal(await unsupported.locator('.tape-tags').count(), 0, 'Live risk labels require backend evidence');
  const supported = page.locator('#tape-body tr').filter({ has: page.locator('.symbol', { hasText: /^SUPPORTED$/ }) });
  assert.equal(await supported.locator('.tape-tags').innerText(), 'few sellers');
  await page.setViewportSize({ width: 390, height: 844 });
  await supported.locator('.tape-tags').click();
  assert.equal(await page.locator('#tape-details').isVisible(), true, 'Touch/click exposes the same evidence');
  assert.ok(await page.locator('#tape-details').evaluate((node) => node.getBoundingClientRect().right <= innerWidth));
  assert.deepEqual(errors, []);
  console.log('tape presentation: compact evidence-backed labels, immediate keyboard/touch details, quiet provenance and unknown USD dash passed');
} finally { await browser.close(); }
