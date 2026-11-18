import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { chromium, launchOptions } from './playwright-env.mjs';
import { buildTraderAccounting } from '../trader-accounting.mjs';

const root = new URL('../', import.meta.url);
const fixtures = Object.fromEntries(await Promise.all(['status', 'overview', 'tape', 'closed', 'traders', 'tokens', 'flow', 'radar'].map(async (name) => [name, JSON.parse(await readFile(new URL(`data/${name}.json`, root)))])));
const wallet = '0x' + '1'.repeat(40), token = '0x' + '2'.repeat(40);
const now = Math.floor(Date.now() / 1000);
const fill = (n, side, usd, raw) => ({ id: `tx${n}:0:${token}:${side}`, tx: `tx${n}`, block: n, ts: now - 30 + n,
  side, usd, amount_raw: String(raw), wallet, token, symbol: 'OBSERVED', handle: wallet,
  origin: 'live-rpc', wallet_source: 'tx-sender', wallet_settlement_verified: true, pool_verified: true, canonicality: 'finalized' });
const report = buildTraderAccounting([fill(1, 'buy', 100, 100), fill(2, 'sell', 60, 40)]);
const status = { ...fixtures.status, source: 'live-rpc', datasets: { analytics: 'observed-history', chain_head: 'live', tape: 'live' },
  processing: { lag_blocks: 1500, lag_seconds: 150, last_error: 'decoder retry pending' },
  coverage_dimensions: Object.fromEntries(['prices', 'history', 'catalog', 'snapshot', 'accounting'].map((name) => [name, { state: 'partial', note: `${name} coverage detail` }])) };
let dashboard = { ...fixtures, status, ...report, accounting: report, large: [], treasury: { configured: false },
  live_activity: { swaps: 3, buys: 2, sells: 1, transactions: 2, known_volume_usd: 30, volume_usd: null, unpriced_swaps: 1, priced_swaps: 2, window_seconds: 300, observed_span_seconds: 10, note: 'Retained observations only; routed transactions may contain several swap legs.' } };
dashboard.overview.last_5m = { buys: 0, sells: 0, volume: 0 };
dashboard.tape = [fill(7, 'buy', null, 100)].map((row) => ({ ...row, pool_verified: false, canonicality: 'unconfirmed' }));
let requests = 0;
const browser = await chromium.launch(launchOptions({ headless: true }));
try {
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  const errors = [];
  page.on('pageerror', (error) => errors.push(error.message));
  await page.route('**/*', async (route) => {
    const url = new URL(route.request().url());
    if (url.host !== 'history.test') return route.abort();
    if (url.pathname === '/api/dashboard') { requests++; return route.fulfill({ json: dashboard }); }
    if (url.pathname === '/api/reference-tape') return route.fulfill({ json: { tape: [], source: { id: 'rhtrenches-public' }, provider_status: { wallets: 147 }, fetched_at: now } });
    const api = url.pathname.match(/^\/api\/([a-z]+)$/)?.[1];
    if (api) return route.fulfill({ json: api === 'status' ? status : fixtures[api] || [] });
    const path = url.pathname === '/' ? 'index.html' : url.pathname.slice(1);
    if (!['index.html', 'app.js', 'pulse-dashboard.js', 'shell.js', 'tape-labels.js', 'tape-controls.js', 'tape-source.js', 'style.css', 'win98.css'].includes(path)) return route.abort();
    return route.fulfill({ body: await readFile(new URL(path, root)), contentType: path.endsWith('.js') ? 'text/javascript' : path.endsWith('.css') ? 'text/css' : 'text/html' });
  });
  await page.goto('http://history.test/', { waitUntil: 'networkidle' });
  // The tape re-renders on a timer, so a cell read through a locator can be replaced mid-read, and a removed element
  // reports an empty font (seen 2026-11-18 in two of four full runs). Read it in one step from a cell still on the page.
  const face = await page.waitForFunction(() => { const cell = document.querySelector('#tape-body td'); return (cell?.isConnected && getComputedStyle(cell).fontFamily) || null; }, null, { timeout: 8000 }).then(handle => handle.jsonValue());
  assert.match(face, /Mono|monospace/i, 'Terminal table text must use a monospace face inside the Win98 frame');
  assert.match(await page.locator('#tape-filter').evaluate((node) => getComputedStyle(node).fontFamily), /Mono|monospace/i);
  assert.doesNotMatch(await page.locator('#tape-window .title-bar-text').evaluate((node) => getComputedStyle(node).fontFamily), /Mono|monospace/i, 'The exterior keeps its Windows typography');
  assert.equal(await page.locator('#live-activity').count(), 1, 'Live swaps need their own activity summary independent of confirmed wallet accounting');
  assert.match(await page.locator('#live-activity').innerText(), /3 observed swap legs/);
  assert.match(await page.locator('#live-activity').innerText(), /\$30\.00 known USD subtotal/);
  assert.match(await page.locator('#live-activity').innerText(), /1 unpriced/);
  assert.match(await page.locator('#live-activity').innerText(), /1,500 blocks/);
  assert.match(await page.locator('#live-activity').innerText(), /decoder retry pending/);
  await page.locator('#tape-body .tape-info').focus();
  assert.match(await page.locator('#tape-details').innerText(), /Pool authentication is not established/, 'Quiet trade details must retain provisional-pool evidence without a second browser tooltip');
  await page.locator('#readout', { hasText: 'CONFIRMED WALLET ACCOUNTING' }).waitFor();
  assert.doesNotMatch(await page.locator('#readout').innerText(), /0\.0 fills\/min/, 'A quiet safe-head window must not present live activity as zero');
  assert.equal(await page.locator('#closed-heading').innerText(), 'OBSERVED SALES');
  assert.match(await page.locator('#closed-body').innerText(), /\+\$20\.00/);
  assert.equal(await page.locator('#closed-body a[href*="fomo.family"], #traders-body a[href*="fomo.family"]').count(), 0);
  assert.equal(await page.locator('#coverage-indicators > div').count(), 5);
  await page.locator('#coverage-panel summary').click();
  assert.match(await page.locator('#coverage-details').innerText(), /history coverage detail/);
  await page.locator('#traders-body .clickable').first().click();
  assert.match(await page.locator('#modal-content').innerText(), /observed.*cost/i);
  assert.match(await page.locator('#modal-content').innerText(), /gas/i);
  await page.locator('#modal-close').click();
  const uncertain = buildTraderAccounting([fill(3, 'sell', 100, 50), fill(4, 'buy', null, 100)]);
  dashboard = { ...dashboard, ...uncertain, accounting: uncertain };
  await page.locator('#refresh-evidence').click();
  await page.waitForFunction(() => document.querySelector('#closed-body')?.textContent.includes('$100.00'));
  assert.doesNotMatch(await page.locator('#traders-body').innerText(), /0%/, 'Unknown win rate must remain unavailable');
  assert.equal(await page.locator('#closed-body tr.buy, #closed-body tr.sell').count(), 0, 'Unknown profit must not be colored as a win');
  assert.doesNotMatch(await page.locator('#readout').innerText(), /NaN|undefined/);
  assert.match(await page.locator('#readout').innerText(), /\$100\.00 known priced subtotal/, 'Missing full volume must retain the explicitly known priced subset');
  assert.ok(requests >= 2, 'Initial load and refresh use coherent dashboard snapshots');
  status.reference_tape_available = true;
  status.capture = { storage: { paused: true, reason: 'Low disk space; capture paused' } };
  await page.reload({ waitUntil: 'networkidle' });
  assert.equal(await page.locator('#live-activity').evaluate((node) => node.open), false, 'Local diagnostics collapse by default for the reference tape');
  assert.equal(await page.locator('#activity-count').isVisible(), false);
  assert.match(await page.locator('#live-activity summary').innerText(), /capture paused/i, 'Paused storage remains visible even while local diagnostics are collapsed');
  await page.locator('#tape-source').selectOption('local');
  assert.equal(await page.locator('#live-activity').evaluate((node) => node.open), true, 'Selecting local observations expands their activity summary');
  assert.equal(await page.locator('#activity-count').isVisible(), true);
  await page.setViewportSize({ width: 390, height: 844 });
  assert.ok(await page.locator('#coverage-panel').evaluate((element) => element.getBoundingClientRect().right <= innerWidth), 'Coverage remains within mobile viewport');
  assert.deepEqual(errors, []);
  console.log('historical dashboard: coherent refresh, observed-cost labels, null-safe output, verified wallet links and responsive coverage passed');
} finally { await browser.close(); }
