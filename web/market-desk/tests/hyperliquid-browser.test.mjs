import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { chromium, launchOptions } from './playwright-env.mjs';

const root = new URL('../', import.meta.url);
const now = Date.now();
const addr = n => '0x' + String(n).padStart(40, '0');
const row = (tid, over = {}) => ({ tid: String(tid), ts_ms: now - 30_000 - Number(tid) * 1000, coin: 'BTC', side: 'buy', px: 65000, sz: 1, usd: 65_000,
  addr: addr(tid), label: '', tier: 'whale', bot: false, kind: 'fill', effect: 'added long', pos_after_usd: 1, anchor_state: 'anchored', ts_future: false, ...over });
const tape = (rows, over = {}) => ({ schema: 'hyperliquid-tape/v1', source: 'https://hyperliquidated.dev', scope: 's', min_usd: 10_000, max_rows: 400,
  lookback_ms: 15 * 60_000, fetched_at_ms: Date.now(), last_attempt_ms: Date.now(), latest_fill_ms: rows[0]?.ts_ms ?? null, skipped_gap_ms: null,
  restarted_at_ms: null, restart_reason: null, state: 'current', error: null, more: false, rows, ...over });
const overview = {
  schema: 'hyperliquid-overview/v1', fetched_at_ms: now, lane_max_age_ms: 900_000,
  events: { state: 'current', fetched_at_ms: now, rows: [
    { id: 1, ts_ms: now - 60_000, read_gap_s: 120, addr: addr(9), label: '', event: 'MYSTERY', coin: 'SOL', side: 'long', delta_usd: 250_000, notional_after: 1, anchored: true, wallet_stale: false },
    { id: 2, ts_ms: now - 90_000, read_gap_s: 120, addr: addr(8), label: '', event: 'CLOSED', coin: 'ETH', side: 'long', delta_usd: 120_000, notional_after: 0, anchored: true, wallet_stale: false }] },
  books: { state: 'current', fetched_at_ms: now, rows: [{ addr: addr(7), label: '', tier: 'whale', gross_usd: 1e6, net_usd: 1e5, long_usd: 55e4, short_usd: 45e4, change_1h_usd: null, change_1h_span_s: null, read_ms: now - 5000, stale: false, biggest: null }] },
};
const forecast = { schema: 'daily-forecast/v1', state: 'current', retrieved_at_ms: now, list_day_utc: '2026-09-27', is_current_day: false, max_age_ms: 36 * 3_600_000,
  bullish: [{ pair: 'BTCUSDT', coin: 'BTC', score: 3.5 }], bearish: [{ pair: 'ETHUSDT', coin: 'ETH', score: -2 }] };

const rows = [row(1), row(2, { coin: 'ETH', side: 'sell', usd: 30_000, anchor_state: 'anchoring', effect: null }), row(3, { coin: 'SOL', usd: 20_000 })];
let tapeBody = tape(rows, { state: 'quiet', latest_fill_ms: now - 10 * 60_000 });
let overviewRequests = 0;
const b = await chromium.launch(launchOptions(process.env.PLAYWRIGHT_CHROME_PATH
  ? { executablePath: process.env.PLAYWRIGHT_CHROME_PATH } : {}));
try {
  const p = await b.newPage({ viewport: { width: 1400, height: 1000 } });
  const errors = [];
  p.on('pageerror', e => errors.push(e.message));
  await p.route('**/*', async route => {
    const url = new URL(route.request().url());
    if (url.host !== 'hl.test') return route.abort();
    if (url.pathname === '/api/hyperliquid/tape') return route.fulfill({ json: tapeBody });
    if (url.pathname === '/api/hyperliquid/overview') { overviewRequests++; return route.fulfill({ json: overview }); }
    if (url.pathname === '/api/hyperliquid/forecast') return route.fulfill({ json: forecast });
    const path = url.pathname === '/hyperliquid' ? 'hyperliquid.html' : url.pathname.slice(1);
    if (!['hyperliquid.html', 'hyperliquid.js', 'hyperliquid.css', 'hyperliquid-explorer.css', 'style.css', 'win98.css', 'instrument.css', 'shell.js'].includes(path)) return route.abort();
    return route.fulfill({ body: await readFile(new URL(path, root)), contentType: path.endsWith('.js') ? 'text/javascript' : path.endsWith('.css') ? 'text/css' : 'text/html' });
  });
  await p.goto('http://hl.test/hyperliquid');
  await p.waitForFunction(() => document.querySelectorAll('#hyper-tape-rows tr[data-tid]').length === 3);
  await p.waitForFunction(() => document.querySelectorAll('#hyper-events tr.hyper-data-row').length === 2);
  assert.equal(await p.locator('#hyper-events tr.hyper-data-row').count(), 2, 'book moves render as comparable table rows');
  assert.equal(await p.locator('#hyper-books tr.hyper-data-row').count(), 1, 'tracked books render as table rows');
  await p.fill('#hyper-events-search', 'ETH');
  assert.equal(await p.locator('#hyper-events tr.hyper-data-row').count(), 1, 'move search filters rows');
  await p.fill('#hyper-events-search', '');
  await p.selectOption('#hyper-events-kind', 'CLOSED');
  assert.equal(await p.locator('#hyper-events tr.hyper-data-row').count(), 1, 'move type filters rows');
  await p.selectOption('#hyper-events-kind', 'all');
  await p.fill('#hyper-books-search', 'not-a-wallet');
  assert.match(await p.locator('#hyper-books').innerText(), /No tracked books match this search/);
  await p.fill('#hyper-books-search', '');

  // Wording: no unproven "aggressor" claims, source anchor is labelled as the source's claim.
  const body = await p.locator('body').innerText();
  assert.doesNotMatch(body, /aggressor/i, 'page must not call the reported side the aggressor');
  assert.match(await p.locator('.hyper-tape-evidence.is-anchored').first().innerText(), /Source anchor/);
  assert.match(await p.locator('.hyper-tape-evidence.is-pending').first().innerText(), /Not yet reported/);
  assert.doesNotMatch(body, /Pending at source|Venue read/);
  assert.match(await p.locator('#hyper-tape-context').innerText(), /1\/3 retained fills have no position effect reported yet/);

  // Unknown event types show the source's own name; known ones get a verb.
  const events = await p.locator('#hyper-events').innerText();
  assert.match(events, /MYSTERY/);
  assert.match(events, /\$250K · MYSTERY/);
  assert.doesNotMatch(events, /\$250K added/, 'unknown events must not be labelled as added');
  assert.match(events, /\$120K closed/);

  // Payload-driven copy, zone label, quiet-market state, source link.
  assert.match(await p.locator('#hyper-radar-cap').innerText(), /^400$/);
  assert.match(await p.locator('#hyper-radar-min').innerText(), /\$10K/);
  assert.match(await p.locator('#hyper-tape-zone').innerText(), /^Time \([A-Z]{2,5}(?:[+-]\d+)?\)$/i);
  assert.match(await p.locator('#hyper-tape-state').innerText(), /SOURCE OK · NO NEW FILLS/);
  assert.match(await p.locator('#hyper-tape-age').innerText(), /Latest fill 10m ago/);
  const link = p.locator('.hyper-forecast-intro a[href="https://stats.scottphillipstrading.com/forecast/"]');
  assert.equal(await link.getAttribute('rel'), 'noopener noreferrer');
  assert.match(await p.locator('#hyper-forecast-heading').textContent(), /Pairs to investigate · list retrieved 2026-09-27/, 'an old list is not headed as today\'s');

  // Shell: decorative menu items, missing desktop icons, no live regions on data lists.
  assert.equal(await p.locator('.menu-bar span[aria-hidden="true"]').count(), 3);
  assert.equal(await p.locator('.desktop-icon[href="/account"]').count(), 1);
  assert.equal(await p.locator('.desktop-icon[href="/api/status"]').count(), 1);
  assert.equal(await p.locator('#hyper-events[aria-live], #hyper-books[aria-live]').count(), 0, 'data lists are not live regions');
  assert.equal(await p.locator('[role="status"]').count(), 1, 'one concise status region');

  // No screen-reader churn: status text is rewritten only when it changes, across several clock ticks.
  await p.evaluate(() => {
    window.__mutations = 0;
    new MutationObserver(records => { window.__mutations += records.length; })
      .observe(document.getElementById('hyper-tape-state'), { childList: true, characterData: true, subtree: true });
  });
  await p.waitForTimeout(2300);
  assert.equal(await p.evaluate(() => window.__mutations), 0, 'unchanged status text must not be rewritten');

  // Unchanged rows keep their DOM node across polls; a changed row is replaced; min filter survives coin selection.
  await p.evaluate(() => { for (const tr of document.querySelectorAll('#hyper-tape-rows tr[data-tid]')) tr.__kept = tr.dataset.tid; });
  tapeBody = tape([rows[0], { ...rows[1], anchor_state: 'anchored', effect: 'opened short' }, rows[2]], { state: 'current' });
  await p.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
  await p.waitForFunction(() => /opened short/.test(document.getElementById('hyper-tape-rows').innerText));
  const kept = await p.evaluate(() => [...document.querySelectorAll('#hyper-tape-rows tr[data-tid]')].map(tr => [tr.dataset.tid, tr.__kept ?? null]));
  assert.deepEqual(kept, [['1', '1'], ['2', null], ['3', '3']], 'rows 1 and 3 keep their nodes; row 2 was rebuilt because it changed');

  // Hyperliquid's own fill record replaces the lagging source: it wins over a source claim, and lookups in flight or not found say so.
  tapeBody = tape([
    { ...rows[0], venue: { state: 'matched', dir: 'Close Long', start_position: 2, sz: 1, closed_pnl: -75.9, bias: 'long-exit', effect: 'Cut long → 1 BTC · PnL −$76' } },
    { ...rows[1], venue: { state: 'pending' } },
    { ...rows[2], anchor_state: 'anchoring', effect: null, venue: { state: 'not_found' } },
  ], { state: 'current', venue: { source: 'https://api.hyperliquid.xyz/info', lookups_per_minute: 20, lookups: 3, error: null, paused_until_ms: null } });
  await p.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
  await p.waitForFunction(() => /Cut long/.test(document.getElementById('hyper-tape-rows').innerText));
  const effectOf = tid => p.locator(`#hyper-tape-rows tr[data-tid="${tid}"] .hyper-tape-effect`).innerText();
  assert.match(await effectOf(1), /Long exit\s*Hyperliquid fill\s*Cut long → 1 BTC · PnL −\$76/, 'venue record overrides the source\'s "added long"');
  assert.match(await effectOf(2), /Pending\s*Looking up at Hyperliquid/);
  assert.match(await effectOf(3), /Unknown\s*Not found at Hyperliquid/);
  assert.equal(await p.locator('#hyper-tape-rows .hyper-bias.is-unclear').count(), 0, 'no row is left Unclear');
  assert.match(await p.locator('#hyper-tape-context').innerText(), /1\/3 retained fills matched to Hyperliquid's fill record · 1 looking up · 1 not found/);
  await p.selectOption('#hyper-tape-min', '25000');
  await p.locator('.hyper-radar-row[data-coin="BTC"]').click();
  assert.equal(await p.inputValue('#hyper-tape-min'), '25000', 'selecting a coin must not reset the minimum size');
  assert.equal(await p.inputValue('#hyper-tape-search'), 'BTC');

  // Refresh does not flicker the books status back to "Reading…".
  await p.evaluate(() => {
    window.__stateWrites = 0;
    new MutationObserver(records => { window.__stateWrites += records.length; })
      .observe(document.getElementById('hyper-state'), { childList: true, characterData: true, subtree: true });
  });
  const before = overviewRequests;
  await p.locator('#hyper-refresh').click();
  await p.waitForFunction(() => !document.getElementById('hyper-refresh').disabled);
  assert.ok(overviewRequests > before, 'refresh requested the overview');
  assert.equal(await p.evaluate(() => window.__stateWrites), 0, 'books status must not flicker on refresh');

  // Bridge outage while rows are on screen: rows stay, state says stale rather than pretending or blanking.
  await p.route('**/api/hyperliquid/tape', route => route.abort());
  await p.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
  await p.waitForFunction(() => /SOURCE ERROR/.test(document.getElementById('hyper-tape-state').textContent));
  assert.ok(await p.locator('#hyper-tape-rows tr[data-tid]').count() > 0, 'rows stay visible during an outage');

  await p.setViewportSize({ width: 390, height: 844 });
  await p.waitForTimeout(200);
  assert.ok(await p.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth + 1), 'no horizontal overflow on mobile');
  assert.deepEqual(errors, []);
  console.log('hyperliquid UI: reported-side wording, unknown events, payload copy, zone label, quiet state, node retention, no status churn, filter kept, outage hold passed');
} finally { await b.close(); }
