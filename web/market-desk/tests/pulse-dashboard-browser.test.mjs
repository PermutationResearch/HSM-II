import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { chromium, launchOptions } from './playwright-env.mjs';

const root = new URL('../', import.meta.url);
const names = ['status', 'overview', 'tape', 'closed', 'traders', 'tokens', 'flow', 'radar'];
const data = Object.fromEntries(await Promise.all(names.map(async (name) => [name, JSON.parse(await readFile(new URL(`data/${name}.json`, root)))])));
const now = Math.floor(Date.now() / 1000);
const token = (digit) => `0x${digit.repeat(40)}`;
const tokenDigits = { ALPHA: '1', BETA: '2', RISKY: '3', OLD: '4', STOCK: '5' };
const row = (id, symbol, side, usd, age, handle, flags = []) => ({
  ...data.tape[0], id, token: token(tokenDigits[symbol]), symbol, side, usd, ts: now - age,
  handle, wallet: token(id.slice(-1)), origin: 'rhtrenches-public', flags, provider_labels: flags,
});
const referenceRows = [
  row('row1', 'ALPHA', 'buy', 2_000, 60, 'buyer-a'),
  row('row2', 'ALPHA', 'buy', 1_000, 120, 'buyer-b'),
  row('row3', 'ALPHA', 'sell', 250, 180, 'seller-a'),
  row('row4', 'BETA', 'sell', 4_000, 90, 'seller-b'),
  row('row5', 'BETA', 'buy', 100, 150, 'buyer-c'),
  row('row6', 'RISKY', 'buy', 20_000, 30, 'buyer-d', ['potential honeypot']),
  row('row7', 'OLD', 'buy', 50_000, 1_900, 'buyer-e'),
  { ...row('row8', 'STOCK', 'buy', 90_000, 30, 'buyer-f'), is_stock: 1 },
];
const referenceTokens = [
  { token: token(tokenDigits.ALPHA), symbol: 'ALPHA', is_stock: 0, liquidity: 100_000, change24: 32, flags: [], origin: 'rhtrenches-public' },
  { token: token(tokenDigits.BETA), symbol: 'BETA', is_stock: 0, liquidity: 80_000, change24: -12, flags: [], origin: 'rhtrenches-public' },
  { token: token(tokenDigits.RISKY), symbol: 'RISKY', is_stock: 0, liquidity: 10_000, change24: 900, flags: ['potential honeypot'], origin: 'rhtrenches-public' },
  { token: token(tokenDigits.STOCK), symbol: 'STOCK', is_stock: 1, liquidity: 200_000, change24: 80, flags: [], origin: 'rhtrenches-public' },
];
data.status = { ...data.status, reference_tape_available: true, snapshot_ts: now, datasets: { analytics: 'snapshot', tape: 'snapshot', chain_head: 'unavailable' } };

const browser = await chromium.launch(launchOptions({ headless: true, executablePath: '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome' }));
try {
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  const errors = [];
  page.on('pageerror', (error) => errors.push(error.message));
  await page.routeWebSocket('**/ws', () => {});
  await page.route('**/*', async (route) => {
    const url = new URL(route.request().url());
    if (url.host !== 'pulse.test') return route.abort();
    if (url.pathname === '/api/reference-tape') return route.fulfill({ json: {
      revision: 1, instance_id: 'pulse', tape: referenceRows, tokens: referenceTokens, token_signals: [],
      token_signals_fetched_at: now, source: { id: 'rhtrenches-public' }, provider_status: { wallets: 5 }, fetched_at: now,
    } });
    const api = url.pathname.match(/^\/api\/([a-z]+)$/)?.[1];
    if (api) return route.fulfill({ json: data[api] || [] });
    const path = url.pathname === '/' ? 'index.html' : url.pathname.slice(1);
    if (!['index.html', 'app.js', 'pulse-dashboard.js', 'shell.js', 'tape-labels.js', 'tape-controls.js', 'tape-source.js', 'style.css', 'win98.css'].includes(path)) return route.abort();
    return route.fulfill({ body: await readFile(new URL(path, root)), contentType: path.endsWith('.js') ? 'text/javascript' : path.endsWith('.css') ? 'text/css' : 'text/html' });
  });

  await page.goto('http://pulse.test/', { waitUntil: 'networkidle' });
  await page.locator('#tape-body', { hasText: 'ALPHA' }).waitFor();
  await page.locator('#meme-board').waitFor();
  assert.match(await page.locator('#board-winners').innerText(), /ALPHA.*\+32\.0%/s, '24h winners use fresh provider price data');
  assert.doesNotMatch(await page.locator('#meme-board').innerText(), /STOCK/, 'Meme board excludes stock tokens');
  assert.match(await page.locator('#board-risk').innerText(), /RISKY.*potential honeypot/s, 'Risk lane explains source warnings');
  assert.doesNotMatch(await page.locator('#board-winners').innerText(), /RISKY/, 'Flagged pump is not presented as a clean winner');
  assert.match(await page.locator('#board-watch').innerText(), /ALPHA.*2 buyers.*\+32\.0%/s, 'Research queue connects observed buyer breadth with the provider price move');
  assert.doesNotMatch(await page.locator('#board-watch').innerText(), /RISKY/, 'Flagged buying is kept out of the research queue');
  assert.match(await page.locator('#board-buy-total').innerText(), /\$23,100/, 'Headline buying excludes stock and old rows');
  assert.match(await page.locator('#board-net-total').innerText(), /\+\$18,850/, 'Net flow matches priced buys less priced sells');
  assert.equal(await page.locator('#clean-toggle').innerText(), 'cclean:off', 'Clean must be visible in the shortcut bar');
  await page.locator('#clean-toggle').click();
  assert.equal(await page.locator('#tape-clean').isChecked(), true, 'Visible C control toggles the clean filter');
  assert.equal(await page.locator('#clean-toggle').innerText(), 'cclean:on');
  await page.keyboard.press('c');
  assert.equal(await page.locator('#tape-clean').isChecked(), false, 'C keyboard shortcut toggles clean back off');

  await page.locator('#pulse-shortcut').click();
  await page.locator('#pulse-dashboard').waitFor();
  assert.equal(await page.locator('[data-tab="pulse"]').evaluate((node) => node.classList.contains('is-active')), true);
  assert.match(await page.locator('#pulse-bought').innerText(), /ALPHA.*\$3,000/s, 'Most bought aggregates the rolling 30-minute buys');
  assert.match(await page.locator('#pulse-sold').innerText(), /BETA.*\$4,000/s, 'Most sold aggregates the rolling 30-minute sells');
  assert.match(await page.locator('#pulse-potential').innerText(), /ALPHA/s, 'Potential ranks clean buy momentum');
  assert.doesNotMatch(await page.locator('#pulse-potential').innerText(), /RISKY/, 'Potential excludes tokens carrying warning labels');
  assert.doesNotMatch(await page.locator('#pulse-dashboard').innerText(), /\bOLD\b/, 'Rows older than 30 minutes stay excluded');
  assert.match(await page.locator('#tab-note').innerText(), /retained.*not complete/i, 'Coverage limits remain visible');

  await page.keyboard.press('d');
  assert.equal(await page.locator('[data-tab="pulse"]').evaluate((node) => node.classList.contains('is-active')), true, 'D opens the 30-minute dashboard');
  assert.equal(await page.locator('[data-tab="pulse"]').getAttribute('aria-selected'), 'true', 'The selected analytics view is announced to assistive technology');
  await page.locator('[data-tab="pulse"]').focus();
  await page.keyboard.press('ArrowRight');
  assert.equal(await page.locator('[data-tab="treasury"]').getAttribute('aria-selected'), 'true', 'ArrowRight moves to the next analytics view');
  await page.keyboard.press('Home');
  assert.equal(await page.locator('[data-tab="tokens"]').getAttribute('aria-selected'), 'true', 'Home selects the first analytics view');
  assert.deepEqual(errors, []);
  console.log('30m pulse: visible clean shortcut, rolling ranks, clean potential and coverage labels passed');
} finally {
  await browser.close();
}
