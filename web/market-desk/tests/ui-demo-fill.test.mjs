// Offline (fixture) mode generates fake fills every few seconds. They must be
// labelled "demo" in the row, must not grow the table without bound, and every
// link that interpolates a trader handle must percent-encode it.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { extname } from 'node:path';
import { chromium, launchOptions } from './playwright-env.mjs';
// UI_ROOT serves an older copy of the site for red/green proof.
const root = process.env.UI_ROOT ? new URL(`file://${process.env.UI_ROOT.replace(/\/?$/, '/')}`) : new URL('../', import.meta.url);
const types = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.json': 'application/json' };
const browser = await chromium.launch(launchOptions());
try {
  const page = await browser.newPage({ viewport: { width: 1300, height: 900 } });
  const errors = []; page.on('pageerror', (error) => errors.push(error.message));
  await page.route('**/*', async (route) => {
    const url = new URL(route.request().url());
    if (url.host !== 'demo.test' || url.pathname.startsWith('/api/') || url.pathname === '/ws') return route.abort();
    const file = url.pathname === '/' ? 'index.html' : url.pathname.slice(1);
    if (file.includes('..')) return route.abort();
    try { return route.fulfill({ body: await readFile(new URL(file, root)), contentType: types[extname(file)] || 'application/octet-stream' }); } catch { return route.fulfill({ status: 404, body: 'not found' }); }
  });
  await page.goto('http://demo.test/');
  await page.waitForSelector('#tape-body tr');
  assert.match(await page.locator('#session').innerText(), /^demo session/, 'the session readout names demo fills');
  const result = await page.evaluate(() => {
    const cap = WINDOW_LIMITS[state.window];
    const before = document.querySelectorAll('#tape-body tr').length;
    for (let i = 0; i < cap + 60; i += 1) showSyntheticFill();
    const rows = [...document.querySelectorAll('#tape-body tr')];
    const demo = rows.filter((row) => row.classList.contains('demo-fill'));
    return { cap, before, total: rows.length, demo: demo.length, allLabelled: demo.every((row) => row.querySelector('.demo-tag')?.textContent === 'demo' && /demo/i.test(row.textContent)), fomo: fomoUrl('a b/c?x=1#y') };
  });
  assert.ok(result.demo > 0, 'synthetic fills were prepended');
  assert.ok(result.total <= result.cap, `tape rows capped at ${result.cap}, found ${result.total}`);
  assert.equal(result.allLabelled, true, 'every synthetic row is visibly labelled demo');
  assert.equal(result.fomo, 'https://fomo.family/profile/a%20b%2Fc%3Fx%3D1%23y', 'handle is percent-encoded in the profile URL');
  assert.deepEqual(errors, []);
  console.log(`demo fills: ${result.demo} labelled rows, table held at ${result.total}/${result.cap}, handles encoded passed`);
} finally { await browser.close(); }
