import { writeOfficialFixture } from './official-fixture.mjs';
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdtempSync, writeFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { chromium, launchOptions } from './playwright-env.mjs';

const dir = mkdtempSync(join(tmpdir(), "stock-screener-"));
const address = "0x980dcf6766fa79f5cf0c4aadb3ab477ff15a9619";
writeFileSync(join(dir, "issuers.json"), JSON.stringify({ schema: "issuers/v1", issuers: [
  { address, symbol: "IBM", name: "IBM • Robinhood Token", decimals: 18, proved_at: 1788626274 },
] }));
writeOfficialFixture(join(dir, 'official.json'), [{address,symbol:'IBM'}]);
const server = spawn(process.execPath, ["server.mjs"], {
  cwd: new URL("..", import.meta.url),
  env: { ...process.env, PORT: "8134", OFFICIAL_STOCK_SEED_PATH: join(dir, "official.json"), OFFICIAL_STOCK_CACHE_PATH: "", RPC_DISABLED: "1", CAPTURE_DB_PATH: "", STATE_PATH: join(dir, "state.json"), ISSUER_REGISTRY_PATH: join(dir, "issuers.json") },
  stdio: ["ignore", "pipe", "pipe"],
});
let log = "", browser;
server.stdout.on("data", (data) => { log += data; });
server.stderr.on("data", (data) => { log += data; });
const base = "http://127.0.0.1:8134";
try {
  let ready = false;
  for (let i = 0; i < 50; i++) {
    try { if ((await fetch(`${base}/api/status`)).ok) { ready = true; break; } } catch {}
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  assert.ok(ready, `test server must start: ${log}`);
  const response = await fetch(`${base}/api/stocks`);
  assert.equal(response.status, 200, "separate stock screener API must exist");
  const payload = await response.json();
  assert.equal(payload.schema, "stocks/v1");
  assert.equal(payload.head_live, false, "offline evidence must not claim a live head");
  assert.deepEqual(payload.rows.map((row) => row.token), [address], "only the proven IBM belongs in the stock universe; the snapshot impostor does not");
  assert.equal(payload.rows[0].trade_price_usd, null, "snapshot trades must not become current stock prices");
  assert.equal(payload.rows[0].oracle_status, "no_feed");
  assert.equal(payload.rows[0].oracle_usd, null, "unknown reference price remains null");
  assert.equal(payload.stock_buyers.schema, "stock-buyers/v1", "stock API includes a separately qualified repeat-buyer screen");

  browser = await chromium.launch(launchOptions({ headless: true, ...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH ? { executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH } : {}) }));
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
  for (const path of ["/", "/verify"]) {
    await page.goto(`${base}${path}`, { waitUntil: "networkidle" });
    assert.equal(await page.locator('.desktop-icons a[href="/stocks"]').count(), 1, `desktop shortcut must appear on ${path}`);
  }
  await page.locator('.desktop-icons a[href="/stocks"]').click();
  assert.equal(await page.locator('#stock-flow-view').isVisible(), true, 'money flow opens first');
  await page.getByRole('tab', { name: 'Screener', exact: true }).click();
  await page.locator("#stock-body a", { hasText: "IBM" }).first().waitFor();
  assert.equal(new URL(page.url()).pathname, "/stocks");
  assert.equal(await page.locator('.desktop-icon.selected[href="/stocks"]').count(), 1);

  assert.match(await page.locator('#stock-body').innerText(), /No matching Chainlink feed/);
  assert.match(await page.locator('#stock-body').innerText(), /No trades observed/);
  const row = payload.rows[0];
  const data = { ...payload, coverage: { ...payload.coverage, catalog: { official: { state: 'current', listed_contracts: 4, fetched_at: payload.generated_at }, state: 'checking', pending_candidates: 24 } }, rows: [
    { ...row, identity_status: "verified", token: "0x" + "1".repeat(40), symbol: "AAPL", name: "Apple", trade_price_usd: 210, observed_trades: 5, observed_volume_usd: 1000, net_usd: -500, trade_ts: payload.generated_at, momentum_5m_pct: 2, momentum_15m_pct: 4, momentum_60m_pct: 8, volume_ratio_5m: 2, volatility_1m_pct: 1, intraday_asof: Math.floor(Date.now()/1000)-60, intraday_status: 'ready' },
    { ...row, identity_status: "verified", token: "0x" + "2".repeat(40), symbol: "TSLA", name: "Tesla", trade_price_usd: 300, observed_trades: 9, observed_volume_usd: 4000, net_usd: 2000, trade_ts: payload.generated_at, momentum_5m_pct: -1, momentum_15m_pct: -2, volatility_1m_pct: null, intraday_asof: Math.floor(Date.now()/1000)-60, intraday_status: 'ready' },
    { ...row, identity_status: "verified", token: "0x" + "4".repeat(40), symbol: "NVDA", name: "Nvidia", display_price_usd: 180, display_price_kind: 'share_quote', observed_trades: 0, observed_volume_usd: null, net_usd: null, momentum_5m_pct: null, momentum_15m_pct: null, momentum_60m_pct: null, volume_ratio_5m: null, volatility_1m_pct: null, intraday_status: 'warming', intraday_coverage_minutes: 0, quote_status: 'ready', quote_asof: Math.floor(Date.now()/1000) - 20, quote_since: Math.floor(Date.now()/1000) - 3600, quote_points: 120, quote_coverage_minutes: 16, quote_move_5m_pct: 0.8, quote_move_15m_pct: 1.2, quote_move_60m_pct: -0.5, quote_volatility_1m_pct: 0.3, quote_note: 'Robinhood quote midpoints', activity_events_1h: 12 },
    { ...row, name: '<img src=x onerror="alert(1)">', observed_trades: 0, observed_volume_usd: null, net_usd: null },
  ], stock_buyers: {
    coverage: { qualified_wallets: 1, note: 'Observed repeat buyers only.' },
    rows: [{ wallet: "0x" + "9".repeat(40), stock_buy_transactions: 3, distinct_stocks: 2, observed_spend_usd: 250, latest_buy_ts: payload.generated_at, stocks: [{ identity_status: "verified", token: "0x" + "1".repeat(40), symbol: 'AAPL' }, { identity_status: "verified", token: "0x" + "2".repeat(40), symbol: 'TSLA' }] }],
  } };
  data.candidates = [{...data.rows[0], token: "0x" + "f".repeat(40), symbol: "COPYCAT", identity_status: "candidate", oracle_usd: null, oracle_status: "issuer_unverified"}];
  data.rows[2].display_price_unit = 'share'; data.rows[2].token_conversion_status = 'multiplier_unavailable';
  await page.route("**/api/stocks", (route) => route.fulfill({ json: data }));
  await page.locator("#stock-refresh").click();
  await page.locator("#stock-body a", { hasText: "AAPL" }).first().waitFor();
  assert.equal(await page.locator('#stock-momentum-board').isVisible(), true, 'stock screener shows a momentum overview');
  assert.deepEqual(await page.locator('#stock-momentum-gainers .stock-mover-symbol').allTextContents(), ['AAPL', 'NVDA'], 'gainers rank fresh trade and quote moves');
  assert.deepEqual(await page.locator('#stock-momentum-decliners .stock-mover-symbol').allTextContents(), ['TSLA'], 'decliners are visible beside gainers');
  assert.match(await page.locator('#stock-momentum-board').innerText(), /\+4\.00%[\s\S]*On-chain trades/);
  assert.match(await page.locator('#stock-momentum-board').innerText(), /\+1\.20%[\s\S]*Robinhood quotes/);
  assert.equal(await page.locator('#stock-momentum-board img').count(), 0, 'the board renders untrusted names as text');
  await page.locator('[data-momentum-window="momentum_5m_pct"]').click();
  assert.match(await page.locator('#stock-momentum-gainers').innerText(), /AAPL[\s\S]*\+2\.00%/);
  await page.locator('[data-momentum-window="momentum_15m_pct"]').click();
  assert.match(await page.locator('#stock-catalog-progress').innerText(), /Official directory: current/);
  assert.equal(await page.locator("#stock-body img").count(), 0, "chain names must render as text, not markup");
  assert.match(await page.locator('#stock-buyers-body').innerText(), /3\s+2\s+\$250\.00/, 'Repeat-buyer screen shows only its observed purchase evidence');
  assert.deepEqual(await page.locator('#stock-buyers-body a[href^="/verify/"]').allTextContents(), ['AAPL', 'TSLA'], 'Repeat-buyer stocks link to their contract verification');
  assert.equal(await page.locator('#stock-signal').count(), 1, 'Screener needs an intraday signal filter');
  await page.locator('#stock-signal').selectOption('rising');
  assert.deepEqual(await page.locator('#stock-body .stock-symbol > a').allTextContents(), ['AAPL', 'NVDA'], 'Rising filter accepts trade momentum and fresh quote momentum');
  const nvdaRow = page.locator('#stock-body tr').filter({ has: page.locator('.stock-symbol > a', { hasText: 'NVDA' }) });
  assert.match(await nvdaRow.innerText(), /\+0\.80%\s*Robinhood quotes[\s\S]*\+1\.20%\s*Robinhood quotes[\s\S]*-0\.50%\s*Robinhood quotes/, 'quote-derived moves are shown and labeled by source');
  assert.match(await nvdaRow.innerText(), /0\.30%\s*Robinhood quotes/, 'quote-derived volatility is labeled');
  assert.match(await nvdaRow.innerText(), /Vol from Robinhood quotes/, 'measured sizing from quote volatility says so');
  assert.match(await nvdaRow.locator('.stock-size').innerText(), /\$/, 'quote volatility is a measurement, so measured sizing produces a ceiling');
  assert.match(await nvdaRow.innerText(), /Needs 10 complete USD minutes/, 'volume ratio still needs trades');
  assert.doesNotMatch(await nvdaRow.innerText(), /consecutive priced min/, 'long coverage notes stay in the title, not the cell');
  assert.match(await nvdaRow.locator('.stock-main-price').innerText(), /Per share, not per token · multiplier not in catalog/, 'a per-share price in the Price column says so and why');
  assert.match(await page.locator('#stock-momentum-gainers').innerText(), /\$180\.00 per share/, 'the momentum board also marks a per-share price');
  // Portfolio Lab sizes only from trade-derived volatility and refuses quote-only rows, so only trade-measured rows offer the link.
  const aaplRowEarly = page.locator('#stock-body tr').filter({ has: page.locator('.stock-symbol > a', { hasText: 'AAPL' }) });
  assert.equal(await aaplRowEarly.locator('a', { hasText: 'Size in Portfolio Lab' }).count(), 1, 'trade-measured volatility offers Portfolio Lab sizing');
  assert.equal(await nvdaRow.locator('a', { hasText: 'Size in Portfolio Lab' }).count(), 0, 'quote-only volatility does not offer a link Portfolio Lab would refuse');
  assert.equal(await nvdaRow.locator('a', { hasText: 'Add to portfolio' }).count(), 1);
  // Rising needs 5m and 15m from one source; a trade 5m next to a quote 15m is not one signal, and the true quote span is shown.
  const aapl = data.rows[0], before = { ...aapl };
  Object.assign(aapl, { momentum_15m_pct: null, quote_status: 'ready', quote_asof: Math.floor(Date.now() / 1000) - 20, quote_since: Math.floor(Date.now() / 1000) - 3600, quote_move_15m_pct: 3, quote_span_15m_seconds: 960 });
  await page.locator('#stock-refresh').click(); await page.getByRole('button', { name: 'Refresh', exact: true }).waitFor();
  assert.deepEqual(await page.locator('#stock-body .stock-symbol > a').allTextContents(), ['NVDA'], 'mixed trade/quote momentum is excluded from Rising');
  await page.locator('#stock-signal').selectOption('all');
  assert.match(await aaplRowEarly.innerText(), /\+3\.00%\s*Robinhood quotes · 16m00s span/, 'a quote move spanning more than its nominal window shows the true span');
  // Identical trade prints give exactly zero volatility: an idle market, not a measurement, so no ceiling and no sizing link.
  await page.locator('#stock-signal').selectOption('all'); aapl.volatility_1m_pct = 0;
  await page.locator('#stock-refresh').click(); await page.getByRole('button', { name: 'Refresh', exact: true }).waitFor();
  assert.doesNotMatch(await aaplRowEarly.locator('.stock-size').innerText(), /\$/, 'zero trade volatility yields no dollar ceiling');
  assert.equal(await aaplRowEarly.locator('a', { hasText: 'Size in Portfolio Lab' }).count(), 0, 'and no Portfolio Lab sizing link');
  Object.assign(aapl, before); await page.locator('#stock-refresh').click(); await page.getByRole('button', { name: 'Refresh', exact: true }).waitFor(); await page.locator('#stock-signal').selectOption('rising');
  await page.locator('#stock-signal').selectOption('all');
  data.rows[2].quote_move_60m_pct = null; data.rows[2].quote_since = data.rows[2].quote_asof - 1500; data.rows[2].quote_move_5m_pct = 0; data.rows[2].quote_flat_seconds = 900;
  await page.locator('#stock-refresh').click(); await page.getByRole('button', { name: 'Refresh', exact: true }).waitFor();
  await page.waitForFunction(() => /Quotes 25\/60 min/.test(document.querySelector('#stock-body')?.innerText || ''), null, { timeout: 10000 }).catch(() => {});
  assert.match(await nvdaRow.innerText(), /Quotes 25\/60 min/, 'a missing quote window explains its own coverage, not trade coverage');
  assert.match(await nvdaRow.innerText(), /0\.00%\s*Quotes flat 15 min/, 'a flat midpoint is labeled flat, not momentum');
  assert.doesNotMatch(await nvdaRow.locator('.stock-size').innerText(), /\$/, 'flat quotes are not a volatility measurement, so measured sizing yields no ceiling');
  assert.match(await nvdaRow.locator('.stock-size').innerText(), /Quotes flat/);
  data.rows[2].quote_move_60m_pct = -0.5; data.rows[2].quote_move_5m_pct = 0.8; data.rows[2].quote_flat_seconds = 30;
  await page.locator('#stock-refresh').click(); await page.getByRole('button', { name: 'Refresh', exact: true }).waitFor(); await page.locator('#stock-signal').selectOption('rising');
  await page.locator('#stock-signal').selectOption('falling');
  assert.deepEqual(await page.locator('#stock-body .stock-symbol > a').allTextContents(), ['TSLA']);
  await page.locator('#stock-sort').selectOption('activity_events_1h');await page.locator('#stock-direction').selectOption('desc');await page.locator('#stock-signal').selectOption('all');
  assert.equal((await page.locator('#stock-body .stock-symbol > a').allTextContents())[0], 'NVDA', 'events per hour is sortable');await page.locator('#stock-sort').selectOption('symbol');await page.locator('#stock-direction').selectOption('asc');
  await page.locator('#stock-signal').selectOption('volume');
  assert.deepEqual(await page.locator('#stock-body .stock-symbol > a').allTextContents(), ['AAPL']);
  await page.locator('#stock-signal').selectOption('all');
  assert.equal(await page.locator('#stock-body .stock-symbol > a', {hasText:'COPYCAT'}).count(), 0, 'unverified candidates are hidden by default');
  await page.locator('#stock-candidates').check();
  const candidate = page.locator('#stock-body tr').filter({has: page.locator('.stock-symbol > a', {hasText:'COPYCAT'})});
  assert.match(await candidate.innerText(), /Issuer not authenticated/);
  await page.locator('.stock-sizing > summary').click();
  await page.locator('#size-method').selectOption('manual');
  assert.doesNotMatch(await candidate.locator('.stock-size').innerText(), /\$/, 'explicit manual mode cannot size an unauthenticated stock');
  assert.equal(await candidate.locator('a[href^="/portfolio"]').count(), 0, 'candidate has no portfolio admission link');
  await page.locator('#size-method').selectOption('measured');
  await page.locator('.stock-sizing > summary').click();
  await page.locator('#stock-candidates').uncheck();
  const aaplRow = page.locator('#stock-body tr').filter({ has: page.locator('.stock-symbol > a', { hasText: 'AAPL' }) });
  const tslaRow = page.locator('#stock-body tr').filter({ has: page.locator('.stock-symbol > a', { hasText: 'TSLA' }) });
  assert.doesNotMatch(await tslaRow.locator('.stock-size').innerText(), /\$/, 'Missing volatility must not silently produce a stock-specific dollar ceiling');
  await page.locator('.stock-sizing > summary').click();
  await page.locator('#size-method').selectOption('manual');
  assert.match(await tslaRow.locator('.stock-size').innerText(), /2,500\.00/);
  assert.match(await tslaRow.locator('.stock-size').innerText(), /Manual what-if/);
  assert.match(await aaplRow.locator('.stock-size').innerText(), /2,500\.00/, 'Explicit manual mode ignores measured volatility');
  await page.locator('#size-method').selectOption('measured');
  await page.locator('#size-capital').fill('20000');
  await page.locator('#size-risk').fill('0.5');
  await page.locator('#size-stop').fill('2');
  assert.match(await aaplRow.locator('.stock-size').innerText(), /1,290\.99/, 'Volatility widens the stop and reduces risk-budget sizing');
  await page.locator('#size-capital').fill('0');
  assert.match(await page.locator('#stock-sizing-error').innerText(), /capital|value/i);
  assert.equal(await aaplRow.locator('.stock-size').innerText(), '—', 'Invalid capital cannot yield a position size');
  await page.locator('#size-capital').fill('10000');
  assert.equal(await aaplRow.locator('a[href$="&size=1"]').count(), 1, 'Sizing links into the portfolio review workflow');
  const freshAsOf = data.rows[0].intraday_asof;
  data.rows[0].intraday_asof = Math.floor(Date.now()/1000) - 600;
  await page.locator('#stock-refresh').click();
  await page.getByRole('button', { name: 'Refresh', exact: true }).waitFor();
  await page.locator('#stock-signal').selectOption('rising');
  assert.deepEqual(await page.locator('#stock-body .stock-symbol > a').allTextContents(), ['NVDA'], 'A stale trade measurement is not a current momentum signal; fresh quotes still are');
  data.rows[2].quote_status = 'stale';
  await page.locator('#stock-refresh').click();
  await page.getByRole('button', { name: 'Refresh', exact: true }).waitFor();
  assert.equal(await page.locator('#stock-body .stock-symbol > a').count(), 0, 'stale quotes are not a momentum signal either');
  await page.locator('#stock-signal').selectOption('all');
  assert.match(await nvdaRow.innerText(), /Quotes stale/, 'a stale quote row says so in the cell');
  data.rows[2].quote_status = 'ready';
  await page.locator('#stock-signal').selectOption('rising');
  await page.locator('#stock-signal').selectOption('all');
  assert.doesNotMatch(await aaplRow.locator('.stock-size').innerText(), /\$/, 'Stale volatility cannot silently become a manual position size');
  assert.match(await aaplRow.locator('.stock-size').innerText(), /Stale/);
  data.rows[0].intraday_asof = freshAsOf;
  await page.locator('#stock-refresh').click();
  await page.getByRole('button', { name: 'Refresh', exact: true }).waitFor();
  await page.locator("#stock-search").fill("tesla");
  assert.ok((await page.locator("#stock-body").innerText()).includes("TSLA"));
  assert.ok(!(await page.locator("#stock-body").innerText()).includes("AAPL"));
  await page.locator("#stock-search").fill("not-a-stock");
  assert.match(await page.locator("#stock-body").innerText(), /no|nothing/i, "no-result state must explain an empty search");
  await page.locator("#stock-search").fill("");
  await page.locator("#stock-active").check();
  assert.ok(!(await page.locator("#stock-body").innerText()).includes("IBM"), "active filter removes stocks with no observed trades");
  await page.locator("#stock-sort").selectOption("observed_volume_usd");
  assert.match(await page.locator("#stock-body tr").first().innerText(), /TSLA/, "largest observed volume sorts first");
  await page.locator('#stock-active').uncheck();
  const symbols = () => page.locator('#stock-body .stock-symbol > a').allTextContents();
  const volume = page.getByRole('button', { name: 'Observed volume', exact: true });
  assert.equal(await volume.count(), 1, 'Volume header must be a sortable button');
  await volume.click();
  assert.deepEqual(await symbols(), ['AAPL', 'TSLA', 'IBM', 'NVDA'], 'Second selection sorts lowest volume first, missing last');
  assert.equal(await volume.locator('..').getAttribute('aria-sort'), 'ascending');
  await volume.click();
  assert.deepEqual(await symbols(), ['TSLA', 'AAPL', 'IBM', 'NVDA'], 'Header toggles back to highest volume');
  const net = page.getByRole('button', { name: 'Net buys', exact: true });
  await net.click();
  assert.deepEqual(await symbols(), ['TSLA', 'AAPL', 'IBM', 'NVDA'], 'Net buys defaults to highest first');
  await net.focus();
  await page.keyboard.press('Enter');
  assert.deepEqual(await symbols(), ['AAPL', 'TSLA', 'IBM', 'NVDA'], 'Keyboard toggles net buys, with negatives before positives and missing last');
  assert.equal(await page.locator('#stock-sort').inputValue(), 'net_usd');
  assert.equal(await page.locator('#stock-direction').inputValue(), 'asc');
  await page.locator('#stock-refresh').click();
  await page.getByRole('button', { name: 'Refresh', exact: true }).waitFor();
  assert.deepEqual(await symbols(), ['AAPL', 'TSLA', 'IBM', 'NVDA'], 'Refresh preserves selected order');
  await page.locator('#stock-direction').selectOption('desc');
  assert.deepEqual(await symbols(), ['TSLA', 'AAPL', 'IBM', 'NVDA'], 'Direction dropdown controls the same sort');
  assert.equal(await net.locator('..').getAttribute('aria-sort'), 'descending');

  await page.unroute("**/api/stocks");
  data.candidates = [{...data.rows[0], token: "0x" + "f".repeat(40), symbol: "COPYCAT", identity_status: "candidate", oracle_usd: null, oracle_status: "issuer_unverified"}];
  await page.route("**/api/stocks", (route) => route.abort());
  await page.locator("#stock-refresh").click();
  await page.locator("#stock-message").filter({ hasText: /failed|unavailable|could not|connection|refresh/i }).waitFor();
  assert.match(await page.locator("#stock-body").innerText(), /TSLA/, "refresh failure preserves last successful data");
  await page.setViewportSize({ width: 390, height: 844 });
  assert.ok(await page.locator("#stock-search").isVisible());
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1), "mobile table overflow must be contained");
  assert.deepEqual(errors, [], "stock screener must have no uncaught browser errors");
  console.log("stock screener: identity/nulls, momentum filters, risk sizing, stale measurements, sorting, search, failed refresh and mobile passed");
} finally {
  if (browser) await browser.close();
  server.kill("SIGTERM");
  if (server.exitCode === null && server.signalCode === null) await new Promise((resolve) => server.once("close", resolve));
  rmSync(dir, { recursive: true, force: true });
}
