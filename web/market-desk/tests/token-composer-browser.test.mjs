// The real chat, native textarea, composer and host catalog under a same-origin CSP.
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { chromium, launchOptions } from './playwright-env.mjs';
import { playbookCatalog } from '../../research/core/playbooks.mjs';

const assets = Object.fromEntries(await Promise.all([
  ['/', '../../research/ui/local-workspace.html', 'text/html'],
  ['/chat.js', '../../research/ui/chat-workspace.js', 'text/javascript'],
  ['/token-composer.js', '../../research/ui/token-composer.bundle.js', 'text/javascript'],
  ['/token-composer.css', '../../research/ui/token-composer.css', 'text/css'],
  ['/research-registry.js', '../../research/core/json-runtime/research-registry.bundle.js', 'text/javascript'],
].map(async ([route, path, type]) => [route, { body: await readFile(new URL(path, import.meta.url)), type }])));
const sent = [], catalog = playbookCatalog();
let catalogFailure = false, contextFailure = false, contextMissing = false, contextPriceOnly = false;
const contexts = [];
const fixture = symbol => ({
  symbol, name: ({ SPOT: 'Spotify Technology', NFLX: 'Netflix', NVDA: 'NVIDIA Corporation', BTC: 'Bitcoin' })[symbol] || symbol,
  status: 'available', price: { value: symbol === 'NVDA' ? 186.42 : 125.6, currency: 'USD', at: 1795046400,
    change_pct: symbol === 'NFLX' ? -1.26 : 2.31, change_label: 'vs previous session close', label: 'Latest market price', source: 'Browser fixture · not live', evidence_id: 'ev_1111111111111111' },
  latest_event: { title: symbol === 'SPOT' ? 'Morgan Stanley European TMT Conference' : symbol === 'NVDA' ? 'Q3 earnings call' : 'Quarterly results', date: '2026-11-19',
    summary: symbol === 'SPOT' ? 'Q4 guidance implies record MAU additions and a step up in operating income.' : 'Data Center demand still exceeds supply; next-generation systems ramping faster than the last.', source: 'Browser fixture · not live' },
  upcoming_event: { title: 'Q4 2026', date: symbol === 'NFLX' ? '2027-01-20' : '2027-02-02', analysts: 27, source: 'Browser fixture · not live',
    estimates: symbol === 'NFLX' ? { revenue: { value: 11900000000, change_pct: 16.2 }, ebitda: { value: 3040000000, change_pct: 24.8 }, eps: { value: 5.62, change_pct: 29.1 } }
      : { revenue: { value: 5230000000, change_pct: 15.4 }, ebitda: { value: 846000000, change_pct: 16.6 }, eps: { value: 3.28, change_pct: -26 } } },
  chart: { title: 'Price history · last 30 days', unit: 'USD', source: 'Browser fixture · not live', rows: Array.from({ length: 15 }, (_, index) => ({ time: 1792454400 + index * 86400, value: 103 + index * 3 + Math.sin(index) * 5 })) },
  slide: null, missing: [], ...(symbol === 'BTC' ? { latest_event: null, upcoming_event: null } : {}),
});
const server = createServer(async (req, res) => {
  if (req.url === '/composer-catalog') {
    res.writeHead(catalogFailure ? 503 : 200, { 'content-type': 'application/json' });
    return res.end(JSON.stringify(catalogFailure ? { error: 'Unavailable' } : { playbooks: catalog }));
  }
  if (req.url.startsWith('/composer-context?')) {
    const symbols = new URL(req.url, 'http://fixture').searchParams.get('symbols').split(','); contexts.push(symbols);
    res.writeHead(contextFailure ? 503 : 200, { 'content-type': 'application/json' });
    return res.end(JSON.stringify(contextFailure ? { error: 'Unavailable' } : { observed_at: 1795046400, companies: symbols.map(symbol => contextMissing ? { ...fixture(symbol), price: null, latest_event: null, upcoming_event: null, chart: null }
      : contextPriceOnly ? { ...fixture(symbol), latest_event: null, upcoming_event: null } : fixture(symbol)) }));
  }
  if (req.url === '/threads') { res.setHeader('content-type', 'application/json'); return res.end('{"threads":[],"errors":[]}'); }
  if (req.url.startsWith('/launcher?')) {
    res.setHeader('content-type', 'application/json');
    return res.end(JSON.stringify({ results: [{ type: 'playbook', title: 'BTC across Backpack and Hyperliquid', detail: 'Compare venues' }] }));
  }
  if (req.url === '/ask') {
    let raw = ''; for await (const chunk of req) raw += chunk;
    sent.push(JSON.parse(raw));
    res.writeHead(200, { 'content-type': 'application/x-ndjson' });
    return res.end('{"type":"answer","text":"Research complete."}\n{"type":"done"}\n');
  }
  const asset = assets[req.url];
  if (!asset) { res.writeHead(404); return res.end(); }
  res.writeHead(200, { 'content-type': asset.type, 'content-security-policy': "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; connect-src 'self'; img-src 'self' data:; base-uri 'none'" });
  res.end(asset.body);
});
await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
let browser;
try {
  browser = await chromium.launch(launchOptions({ headless: true }));
  for (const width of [1100, 390]) {
    const page = await browser.newPage({ viewport: { width, height: 900 } });
    page.setDefaultTimeout(8000);
    const errors = [], external = [];
    page.on('pageerror', error => errors.push(error.message));
    page.on('request', request => { if (!request.url().startsWith(`http://127.0.0.1:${server.address().port}/`) && !request.url().startsWith('data:')) external.push(request.url()); });
    await page.goto(`http://127.0.0.1:${server.address().port}/`);
    const input = page.getByLabel('Research question'), panel = page.getByRole('region', { name: 'Context before sending' });
    const raw = () => page.locator('#question').inputValue();
    const pills = page.locator('.research-token-editor .company-pill');
    const countBefore = sent.length;
    await page.getByRole('button', { name: 'Switch to light theme' }).click();
    await input.fill('How is Spotify thinking about pricing and guidance');
    await page.locator('.company-pill[data-symbol=SPOT]').waitFor();
    await panel.getByText('Morgan Stanley European TMT Conference').waitFor();
    assert.equal(await raw(), 'How is Spotify thinking about pricing and guidance');
    assert.equal(await input.getAttribute('contenteditable'), 'true');
    assert.equal(await page.locator('.company-pill[data-symbol=SPOT] img').count(), 1, 'the company pill includes its bundled logo');
    assert.ok(await page.evaluate(() => CSS.highlights.get('research-composer-topics')?.size >= 2), 'both topics have yellow browser highlights');
    assert.equal(await panel.getByText('Q4 2026', { exact: true }).count(), 1);
    assert.equal(await panel.locator('.context-price-heading').count(), 0, 'pricing and guidance context has no large price hero');
    assert.equal(await panel.locator('.research-data-tabs:visible').count(), 0, 'full data tabs stay out of the compact context');
    assert.equal(await panel.locator('.research-chart svg,.recharts-wrapper').count(), 0, 'a pricing question leads with company context rather than an unrelated price chart');
    const explore = panel.getByRole('button', { name: 'Explore price history', exact: true });
    await explore.click();
    const dialog = page.getByRole('dialog'); await dialog.waitFor();
    const graph = dialog.locator('.research-chart').first();
    await graph.getByRole('button', { name: '7D', exact: true }).click();
    assert.equal(await graph.getByRole('button', { name: '7D', exact: true }).getAttribute('aria-pressed'), 'true');
    const plot = graph.getByRole('group', { name: /Use left and right arrows/ });
    await plot.focus(); await plot.press('Home');
    const earliest = await graph.locator('.research-chart-readout').innerText();
    await plot.press('End');
    assert.notEqual(await graph.locator('.research-chart-readout').innerText(), earliest, 'keyboard inspection updates the exact observation and timestamp');
    assert.match(await graph.locator('svg').textContent(), /USD/, 'the numeric graph axis names the price unit');
    await graph.getByRole('button', { name: 'All', exact: true }).click();
    await page.keyboard.press('Escape'); await dialog.waitFor({ state: 'hidden' });
    await page.waitForFunction(node => node === document.activeElement, await explore.elementHandle());
    assert.equal(await explore.evaluate(node => node === document.activeElement), true, 'Escape restores focus to the company exploration trigger');
    assert.ok((await panel.innerText()).includes('5.23B'), 'available consensus is formatted rather than fabricated by the UI');
    assert.equal(await panel.locator('.context-actions button').count(), 2, 'topic follow-ups stay focused');
    assert.equal(await panel.getByText('Desk data · preview before sending', { exact: true }).count(), 0, 'the panel omits redundant explanatory chrome');
    assert.equal(sent.length, countBefore, 'context reads do not submit a chat');
    assert.deepEqual(contexts.at(-1), ['SPOT'], 'context requests contain symbols, never the draft text');
    if (process.env.RESEARCH_COMPOSER_SCREENSHOT) { await page.screenshot({ path: `${process.env.RESEARCH_COMPOSER_SCREENSHOT}-spotify-${width}.png` }); await page.locator('.composer').screenshot({ path: `${process.env.RESEARCH_COMPOSER_SCREENSHOT}-spotify-component-${width}.png` }); }

    await page.getByRole('button', { name: 'Switch to dark theme' }).click();
    if (process.env.RESEARCH_COMPOSER_SCREENSHOT) await page.locator('.composer').screenshot({ path: `${process.env.RESEARCH_COMPOSER_SCREENSHOT}-spotify-dark-${width}.png` });
    await page.getByRole('button', { name: 'Switch to light theme' }).click();
    await input.fill('How is Spotify doing on margins vs Netflix');
    await panel.getByRole('tab', { name: 'Compare', exact: true }).waitFor();
    await page.waitForFunction(() => document.querySelectorAll('.research-token-editor .company-pill').length === 2);
    await panel.locator('table').waitFor();
    assert.deepEqual(await panel.locator('tbody th').allTextContents(), ['Revenue est.', 'EBITDA est.', 'EPS est.', 'Reports'], 'consensus comparison keeps only the meaningful report rows');
    assert.match(await panel.locator('tbody tr').first().innerText(), /5\.23B.*11\.9B/s, 'each comparison column keeps its own company figures');
    assert.equal(await panel.getByRole('tab', { name: 'Compare', exact: true }).getAttribute('aria-selected'), 'true');
    assert.deepEqual(await pills.locator('img').count(), 2);
    await panel.getByRole('tab', { name: 'Spotify', exact: true }).click();
    await panel.getByText('Q4 2026', { exact: true }).waitFor();
    assert.equal(await panel.getByText('Morgan Stanley European TMT Conference').count(), 0, 'an unrelated guidance event is suppressed for a margins question');
    await panel.getByRole('tab', { name: 'Spotify', exact: true }).press('End');
    await page.waitForFunction(node => node.getAttribute('aria-selected') === 'true', await panel.getByRole('tab', { name: 'Compare', exact: true }).elementHandle());
    assert.equal(await panel.getByRole('tab', { name: 'Compare', exact: true }).getAttribute('aria-selected'), 'true', 'tabs support keyboard navigation');
    if (process.env.RESEARCH_COMPOSER_SCREENSHOT) { await page.screenshot({ path: `${process.env.RESEARCH_COMPOSER_SCREENSHOT}-compare-${width}.png` }); await page.locator('.composer').screenshot({ path: `${process.env.RESEARCH_COMPOSER_SCREENSHOT}-compare-component-${width}.png` }); }
    await panel.getByRole('button', { name: 'Compare Spotify Technology vs Netflix', exact: true }).click();
    assert.match(await raw(), /Compare Spotify Technology vs Netflix/);
    assert.equal(sent.length, countBefore, 'suggestions update the draft and wait for Send');

    await input.fill('Show Bitcoin price history');
    await page.locator('.company-pill[data-symbol=BTC]').waitFor();
    await panel.locator('.recharts-wrapper').waitFor();
    assert.equal(await panel.locator('.research-data-tabs:visible').count(), 0, 'an explicit price question still uses a compact inline chart');
    assert.ok((await panel.innerText()).includes('USD'), 'the compact price chart preserves its declared source currency');
    if (process.env.RESEARCH_COMPOSER_SCREENSHOT) await page.locator('.composer').screenshot({ path: `${process.env.RESEARCH_COMPOSER_SCREENSHOT}-crypto-price-${width}.png` });
    assert.equal(sent.length, countBefore, 'typing a price question does not submit a chat');

    await input.fill('How is NVIDIA doing');
    await page.locator('.company-pill[data-symbol=NVDA]').waitFor();
    await panel.getByText('Q3 earnings call').waitFor();
    if (process.env.RESEARCH_COMPOSER_SCREENSHOT) await page.screenshot({ path: `${process.env.RESEARCH_COMPOSER_SCREENSHOT}-nvidia-${width}.png` });
    await input.press('Escape');
    assert.equal(await raw(), 'How is NVIDIA doing');
    assert.equal(await pills.count(), 0, 'Escape turns the latest pill back into its original text');
    await input.pressSequentially(' today');
    assert.equal(await pills.count(), 0, 'dismissed companies stay plain text while editing');

    await input.fill(''); await input.pressSequentially('How is Spotify ');
    await page.locator('.company-pill[data-symbol=SPOT]').waitFor();
    await input.press('ControlOrMeta+z');
    assert.equal(await pills.count(), 0, 'undo immediately after conversion restores plain text');
    assert.equal(await raw(), 'How is Spotify ');
    await input.fill('');
    await page.keyboard.press('ControlOrMeta+k');
    await page.getByRole('searchbox', { name: 'Search the desk' }).fill('BTC');
    await page.locator('#launcher-list').getByRole('option').first().click();
    await page.locator('.company-pill[data-symbol=BTC]').waitFor();
    assert.equal(await page.getByRole('button', { name: 'Send', exact: true }).isEnabled(), true, 'the native launcher still populates the React field');

    await input.fill('/venue');
    const menu = page.locator('.token-menu');
    await menu.getByRole('option').first().waitFor();
    await input.press('Enter');
    assert.equal(sent.length, countBefore);
    assert.equal(await raw(), 'Use the BTC across Backpack and Hyperliquid playbook: ');
    await input.press('ControlOrMeta+z');
    assert.equal(await raw(), '/venue', 'command insertion can be undone');
    await input.press('Escape');
    await input.fill('/not-a-command'); await menu.waitFor({ state: 'visible' }); await input.press('Enter');
    assert.equal(sent.length, countBefore, 'an empty command menu never sends');
    await input.press('Escape');
    await input.fill(''); await input.pressSequentially('/'); await menu.getByRole('option').first().waitFor();
    const first = await input.getAttribute('aria-activedescendant');
    await input.press('ArrowDown'); assert.notEqual(await input.getAttribute('aria-activedescendant'), first);
    await input.press('Tab'); assert.equal(await menu.isVisible(), false);

    await input.fill('First line'); await input.press('Shift+Enter'); await input.pressSequentially('Second line');
    assert.equal(await raw(), 'First line\nSecond line');
    await input.fill('BTC'); await input.dispatchEvent('compositionstart'); await input.press('Enter');
    assert.equal(sent.length, countBefore, 'IME confirmation does not send');
    await input.dispatchEvent('compositionend');
    await input.fill('How is Spotify doing on margins vs Netflix');
    await panel.locator('table').waitFor();
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth + 1), false, 'no horizontal page overflow');
    const box = await panel.boundingBox(); assert.ok(box.x >= 0 && box.x + box.width <= width + 1 && box.y >= 0);
    await input.fill('How is $NVDA doing');
    await page.locator('.company-pill[data-symbol=NVDA]').waitFor();
    await input.press('ControlOrMeta+a');
    const copied = await input.evaluate(node => {
      const clipboardData = new DataTransfer();
      node.dispatchEvent(new ClipboardEvent('copy', { clipboardData, bubbles: true, cancelable: true }));
      return clipboardData.getData('text/plain');
    });
    assert.equal(copied, 'How is $NVDA doing', 'copying a branded company preserves the original ticker text');
    await input.fill('');
    await input.evaluate(node => {
      const clipboardData = new DataTransfer(); clipboardData.setData('text/plain', 'Spotify pricing'); clipboardData.setData('text/html', '<b>Spotify</b> pricing');
      node.dispatchEvent(new ClipboardEvent('paste', { clipboardData, bubbles: true, cancelable: true }));
    });
    await page.locator('.company-pill[data-symbol=SPOT]').waitFor();
    assert.equal(await raw(), 'Spotify pricing', 'pasting formatted content keeps a plain-text draft');
    const question = 'Compare $NVDA and Bitcoin on Polymarket: pricing';
    await input.fill(question); await page.waitForFunction(() => document.querySelectorAll('.research-token-editor .company-pill').length >= 3);
    await input.press('Enter'); await page.getByText('Research complete.', { exact: true }).waitFor();
    assert.equal(sent.at(-1).question, question, 'even branded labels send the exact original plain text');
    assert.equal(await raw(), ''); assert.equal(await pills.count(), 0);
    assert.equal(await panel.count(), 0, 'sending closes the pre-send context');
    assert.deepEqual(errors, []); assert.deepEqual(external, []);
    await page.close();
  }
  catalogFailure = true; contextFailure = true;
  const page = await browser.newPage(); page.setDefaultTimeout(8000);
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  await page.getByLabel('Research question').fill('/');
  await page.getByRole('button', { name: 'Retry commands' }).waitFor();
  catalogFailure = false; await page.getByRole('button', { name: 'Retry commands' }).click();
  await page.getByRole('button', { name: 'Retry commands' }).waitFor({ state: 'hidden' });
  await page.getByLabel('Research question').fill('');
  await page.getByLabel('Research question').pressSequentially('/');
  await page.locator('.token-menu').getByRole('option').first().waitFor();
  await page.getByLabel('Research question').press('Escape');
  await page.getByLabel('Research question').fill('How is AAPL doing');
  await page.getByText('Preview unavailable. You can still ask Research.', { exact: true }).waitFor();
  contextFailure = false;
  await page.getByRole('button', { name: 'Retry', exact: true }).click();
  await page.getByRole('region', { name: 'Context before sending' }).getByText('Quarterly results').waitFor();
  contextPriceOnly = true;
  const panel = page.getByRole('region', { name: 'Context before sending' });
  await page.getByLabel('Research question').fill('How is AMZN doing');
  await panel.getByText(/125\.6(?:0)?/).first().waitFor();
  assert.equal(await panel.locator('.recharts-wrapper,.research-chart svg').count(), 0, 'a general company question does not inject an unrelated price chart');
  assert.ok((await panel.innerText()).includes('125.6 USD'), 'a price-only preview leads with the available price');
  assert.equal(await panel.locator('.context-event,.context-report').count(), 0, 'price-only data produces no empty event or consensus cards');
  assert.equal(await panel.locator('.context-actions button').count(), 1);
  await page.getByLabel('Research question').fill('Compare AMZN vs TSLA');
  await panel.locator('table').waitFor();
  assert.deepEqual(await panel.locator('tbody th').allTextContents(), ['Latest price', 'Price change'], 'a price-only comparison has no empty estimate or report rows');
  assert.equal(await panel.locator('.context-comparison-note').count(), 0);
  contextMissing = true;
  await page.getByLabel('Research question').fill('How is MSFT doing');
  await panel.getByText('No preview yet. Ask Research to look it up.', { exact: true }).waitFor();
  assert.equal(await panel.locator('.context-card').count(), 0, 'an unavailable company produces one short note, not empty cards');
  assert.equal(await panel.locator('.context-actions button').count(), 1, 'an unavailable company has one useful follow-up');
  assert.equal(await page.getByText('Quarterly results', { exact: true }).count(), 0, 'an unavailable company never inherits another company event');
  await page.getByLabel('Research question').fill('Compare MSFT vs GOOGL');
  await panel.getByText('No preview yet. Ask Research to look it up.', { exact: true }).waitFor();
  assert.equal(await panel.locator('table').count(), 0, 'an empty comparison does not create a table of dashes');
  await page.close();
  console.log('token composer browser: branded companies, highlighted topics, context/compare, suggestions, keyboard, IME, undo, plain-text submission, CSP and recovery passed at 1100px and 390px');
} catch (error) { console.error('Browser acceptance failure:', error); throw error; } finally { await browser?.close(); await new Promise(resolve => { server.close(resolve); server.closeAllConnections(); }); }
