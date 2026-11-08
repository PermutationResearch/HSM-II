import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
const require = createRequire(import.meta.url);
const { chromium, launchOptions } = await import('./playwright-env.mjs');

const browser = await chromium.launch(launchOptions({ headless: true, ...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH ? { executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH } : {}) }));
try {
  const page = await browser.newPage({ viewport: { width: 390, height: 844 } });
  const report = { status: 'exploratory', symbol: 'NVDA', generated_at: 1700000000,
    coverage: { training_samples: 15, holdout_samples: 4, eligible_samples: 19, pool_observations: 200, assumed_fee_trades: 2 },
    selection: { rule: { feature: 'pool_quote_gap_bps', op: '<=', value: 0 }, train: { trades: 12 }, holdout: { trades: 3, mean_return_pct: 0.12 } },
    catalog: [{ id: 20, rule: { conditions: [{ feature: 'pool_quote_gap_bps', op: '<=', value: 0 }, { feature: 'virtual_usd_reserve', op: '>', value: 1000000 }] }, train: { trades: 10 }, holdout: { trades: 3, mean_return_pct: 0.12, max_drawdown_pct: 0.5 }, forward: { status: 'monitoring', last_signal: 'firing' } }],
    forward: { status: 'stale', last_signal: 'firing', closed: 2, wins: 1, skipped: 3, gaps: 1, assumed_fee_trades: 1, mean_return_pct: -0.03, last_checked_at: 1700000000, last_signal_at: 1700000000 } };
  await page.route('**/*', route => {
    const path = new URL(route.request().url()).pathname;
    if (path === '/research-card.js') return route.fulfill({ contentType: 'text/javascript', body: readFileSync(new URL('../research-card.js', import.meta.url), 'utf8') });
    if (path === '/stocks.css') return route.fulfill({ contentType: 'text/css', body: readFileSync(new URL('../stocks.css', import.meta.url), 'utf8') });
    if (path === '/api/research-report') return route.fulfill({ json: report });
    return route.fulfill({ contentType: 'text/html', body: '<link rel="stylesheet" href="/stocks.css"><section class="research-evidence"><span id="research-status"></span><div id="research-content"></div></section><script type="module" src="/research-card.js"></script>' });
  });
  await page.goto('http://research.test/');
  await page.getByText('NVDA · pool / quote gap <= 0 bps').waitFor();
  const visible = await page.locator('#research-content').innerText();
  await page.getByText('Candidate catalog · 1 rule').click();
  assert.match(await page.locator('#research-content').innerText(), /virtual USD reserve > \$1,000,000/);
  assert.match(visible, /Forward stale/); assert.match(visible, /1 monitoring gaps/);
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), 'mobile card must fit the viewport');
  assert.match(visible, /Forward mean per trade\s*-0.03%/); assert.match(visible, /3 holdout trades/);
  console.log('research card: rule, holdout, stale forward results and mobile viewport passed');
} finally { await browser.close(); }
