import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { chromium, launchOptions } from './playwright-env.mjs';

const root = new URL('../', import.meta.url);
const fixtures = Object.fromEntries(await Promise.all(['status', 'overview', 'tape', 'closed', 'traders', 'tokens', 'flow', 'radar'].map(async name => [name, JSON.parse(await readFile(new URL(`data/${name}.json`, root)))])));
const token = `0x${'2'.repeat(40)}`, wallet = `0x${'a'.repeat(40)}`, tx = `0x${'1'.repeat(64)}`;
fixtures.flow.at(-1).token = token;
const browser = await chromium.launch(launchOptions({ headless: true, ...(process.env.CHROME_EXECUTABLE ? { executablePath: process.env.CHROME_EXECUTABLE } : {}) }));
try {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  await page.route('**/*', async route => {
    const url = new URL(route.request().url());
    if (url.host !== 'trail.test') return route.abort();
    if (url.pathname === '/api/dashboard') return route.fulfill({ json: { ...fixtures, status: fixtures.status, treasury: { configured: false }, large: [] } });
    if (url.pathname === `/api/token-trail/${token}`) return route.fulfill({ json: {
      schema: 'token-trail/v1', token, symbol: 'TEST',
      summary: { text: '1 observed buy and 0 observed sells across 1 wallet in the retained span.' },
      coverage: { note: 'Sampled or incomplete chain history.', scanned: 1, scan_capped: false, token_events: 1, token_capped: false, wallet_count: 1, wallet_capped: false, ledger_capped: false, from_ts: 1000, to_ts: 1000 },
      profiles: [{ wallet, buys: 1, sells: 0, typical_entry_usd: 12, median_observed_hold_seconds: null, matched_sale_lots: 0, repeat_overlap_tokens: 0, observed_change_raw: '100', unmatched_sells: 0 }],
      edges: [], events: [{ tx, block: 7, token, wallet, ts: 1000, side: 'buy', amount_raw: '100', amount_text: '100 TEST', usd_estimate: 12, attribution_source: 'tx-sender + verified wallet settlement', canonicality: 'finalized' }],
    } });
    if (url.pathname === '/api/reference-tape') return route.fulfill({ json: { tape: [], source: { id: 'rhtrenches-public' } } });
    const api = url.pathname.match(/^\/api\/([a-z]+)$/)?.[1];
    if (api) return route.fulfill({ json: fixtures[api] || [] });
    const path = url.pathname === '/' ? 'index.html' : url.pathname.slice(1);
    if (!['index.html', 'app.js', 'pulse-dashboard.js', 'shell.js', 'tape-labels.js', 'tape-controls.js', 'tape-source.js', 'style.css', 'win98.css'].includes(path)) return route.abort();
    const asset = path === 'app.js' && process.env.TRAIL_APP_JS_OVERRIDE ? process.env.TRAIL_APP_JS_OVERRIDE : new URL(path, root);
    return route.fulfill({ body: await readFile(asset), contentType: path.endsWith('.js') ? 'text/javascript' : path.endsWith('.css') ? 'text/css' : 'text/html' });
  });
  await page.goto('http://trail.test/', { waitUntil: 'networkidle' });
  await page.locator('#tab-flow').click();
  await page.locator('.trail-lookup input').fill(token);
  await page.locator('.trail-lookup button').click();
  await page.locator('.token-trail .trail-heading').waitFor();
  assert.ok(await page.locator('.token-trail').evaluate(node => node.compareDocumentPosition(document.querySelector('.trail-view > table')) & Node.DOCUMENT_POSITION_FOLLOWING), 'the result must appear before the long ranking table');
  assert.match(await page.locator('.trail-summary').innerText(), /1 observed buy/);
  assert.equal(await page.locator('.trail-lane').count(), 1);
  assert.equal(await page.locator('.trail-dot').getAttribute('href'), `https://robinhoodchain.blockscout.com/tx/${tx}`);
  assert.match(await page.locator('.token-trail').innerText(), /100 TEST/);
  assert.match(await page.locator('.token-trail').innerText(), /verified wallet settlement/);
  assert.equal(await page.locator('.token-trail a[href$="/block/7"]').count(), 1);
  assert.equal(await page.locator('.token-trail a[href$="/address/' + token + '"]').count() >= 1, true);
  await page.locator('.trail-open').last().click();
  await page.locator('.token-trail .trail-heading').waitFor();
  assert.ok(await page.locator('.token-trail').evaluate(node => { const top = node.getBoundingClientRect().top; return top >= 0 && top < innerHeight; }), 'opening a row must bring its result into view');
  await page.setViewportSize({ width: 390, height: 800 });
  assert.ok(await page.locator('.token-trail').evaluate(node => node.getBoundingClientRect().right <= innerWidth));
  assert.deepEqual(errors, []);
  console.log('token trail browser: lookup, timeline, linked ledger, coverage and mobile containment passed');
} finally { await browser.close(); }
