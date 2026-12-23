// Instant lookups in the page (2026-11-18): in the ⌘K launcher, Enter on a read-only data source reads it now and adds
// its card to the conversation without a question; a source that needs arguments asks for them in a small form first;
// a hit that is not runnable still fills the question box as before. Fixture server; real client.
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { chromium, launchOptions } from './playwright-env.mjs';

const html = await readFile(new URL('../../research/ui/local-workspace.html', import.meta.url), 'utf8');
const chat = await readFile(new URL('../../research/ui/chat-workspace.js', import.meta.url), 'utf8');
const registry = await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js', import.meta.url), 'utf8');
const HITS = [
  { type: 'tool', id: 'get_trading_halts', title: 'get trading halts', detail: 'Current Nasdaq trading halts.', action: { ask: 'Use get_trading_halts: ' }, run: { source: 'Nasdaq Trader trade halts', fields: [{ name: 'symbol', kind: 'text', required: false }] } },
  { type: 'tool', id: 'get_funding', title: 'get funding', detail: 'Perp funding.', action: { ask: 'Use get_funding: ' }, run: { source: 'Hyperliquid perpetuals', fields: [{ name: 'symbol', kind: 'text', required: true, hint: 'Perp symbol, like BTC' }, { name: 'venue', kind: 'choice', required: false, options: ['hyperliquid', 'backpack'] }, { name: 'limit', kind: 'number', required: false }] } },
  { type: 'tool', id: 'create_watch', title: 'create watch', detail: 'Creates a watch.', action: { ask: 'Use create_watch: ' } },
];
const lookups = [], asks = [];
const server = createServer(async (req, res) => {
  const json = (v, status = 200) => { res.statusCode = status; res.setHeader('content-type', 'application/json'); res.end(JSON.stringify(v)); };
  if (req.url === '/chat.js') { res.setHeader('content-type', 'text/javascript'); return res.end(chat); }
  if (req.url === '/research-registry.js') { res.setHeader('content-type', 'text/javascript'); return res.end(registry); }
  if (req.url === '/mcp-app-host.js') { res.setHeader('content-type', 'text/javascript'); return res.end(''); }
  if (req.url === '/threads') return json({ threads: [], errors: [] });
  if (req.url.startsWith('/launcher?')) { const q = new URL(req.url, 'http://x').searchParams.get('q'); return json({ kind: 'launcher', query: q, results: HITS.filter(h => h.title.includes(q)), total: 3 }); }
  if (req.url === '/lookup') { let b = ''; for await (const c of req) b += c; const body = JSON.parse(b); lookups.push(body);
    if (body.args.symbol === 'NOPE') return json({ error: 'get_funding: unknown symbol NOPE' }, 400);
    return json(body.name === 'get_funding' ? { name: 'get_funding', args: body.args, data: { kind: 'funding_fixture', symbol: body.args.symbol, rows: [{ venue: 'hyperliquid', rate_pct: 0.00125 }] }, evidence_id: 'ev_0123456789abcdef', ms: 412, journaled: false }
      : { name: 'get_trading_halts', args: {}, data: { kind: 'trading_halts', rows: [], listed: 0 }, evidence_id: null, ms: 1530, journaled: true }); }
  if (req.url === '/ask') { asks.push(1); return json({ error: 'the fixture answers no questions' }, 400); }
  if (req.url === '/' || req.url.startsWith('/?')) { res.writeHead(200, { 'content-type': 'text/html' }); return res.end(html); }
  json({});
});
await new Promise(r => server.listen(0, '127.0.0.1', r)); let browser;
try {
  browser = await chromium.launch(launchOptions({ headless: true }));
  const page = await (await browser.newContext({ viewport: { width: 1100, height: 900 } })).newPage(); page.setDefaultTimeout(6000);
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  const launcher = page.getByRole('dialog', { name: 'Search the desk' }), search = launcher.getByRole('searchbox');
  const open = async text => { await page.keyboard.press('Control+k'); await search.fill(text); await launcher.getByRole('option').first().waitFor(); };

  // A source with nothing required: Enter reads it and the card is in the conversation, with no question asked.
  await open('halts');
  assert.equal(await launcher.getByRole('option').first().locator('.launcher-type').innerText(), 'INSTANT', 'a runnable source is marked');
  await search.press('Enter');
  await page.locator('#messages').getByText('without a model call').waitFor();
  assert.equal(await launcher.count(), 0, 'the launcher closes once the card is shown');
  assert.deepEqual(lookups[0], { name: 'get_trading_halts', args: {} }, 'a new conversation sends no thread id');
  const messages = () => page.locator('#messages').innerText();
  assert.match(await messages(), /get trading halts/, 'the lookup is shown as the prompt');
  assert.match(await messages(), /Read from Nasdaq Trader trade halts in 1\.5 s, without a model call\./);
  assert.equal(await page.locator('#welcome').count(), 0, 'the welcome screen gives way to the conversation');

  // A source that needs an argument: a form, required first; Enter in the form runs it.
  await open('funding'); await search.press('Enter');
  const form = launcher.getByRole('form', { name: 'Run get funding' });
  await form.waitFor();
  assert.deepEqual(await form.locator('label span').allInnerTexts(), ['symbol', 'venue (optional)', 'limit (optional)']);
  assert.equal(lookups.length, 1, 'nothing runs until the form is submitted');
  await form.locator('[name=symbol]').fill('NOPE'); await form.locator('[name=symbol]').press('Enter');
  await launcher.getByRole('status').getByText('unknown symbol NOPE').waitFor();
  assert.equal(await launcher.count(), 1, 'a refused lookup keeps the form open with the reason');
  await form.locator('[name=symbol]').fill('BTC'); await form.locator('[name=venue]').selectOption('hyperliquid'); await form.locator('[name=limit]').fill('5');
  await form.locator('[name=symbol]').press('Enter');
  await page.locator('#messages').getByText('Evidence ev_0123456789abcdef').waitFor();
  const sent = lookups.at(-1);
  assert.deepEqual([sent.name, sent.args], ['get_funding', { symbol: 'BTC', venue: 'hyperliquid', limit: 5 }], 'text, choice and number arguments are sent typed');
  assert.match(sent.thread_id, /^[0-9a-f-]{36}$/, 'a lookup in an open conversation names it');
  assert.match(await messages(), /get funding · symbol BTC, venue hyperliquid, limit 5/);
  assert.match(await messages(), /Read from Hyperliquid perpetuals in 412 ms, without a model call\. Evidence ev_0123456789abcdef\. Kept as evidence; not yet part of the saved conversation\./);

  // Shift+Enter opens the form of a source that needs nothing, to set an optional argument first.
  await open('halts'); await search.press('Shift+Enter');
  const optional = launcher.getByRole('form', { name: 'Run get trading halts' }); await optional.waitFor();
  assert.deepEqual(await optional.locator('label span').allInnerTexts(), ['symbol (optional)']);
  assert.equal(lookups.length, 3, 'opening the form reads nothing');
  await optional.locator('[name=symbol]').press('Escape');

  // Escape in the form goes back to the list; a hit that cannot run still writes its prompt into the question box.
  await search.fill('funding'); await launcher.getByRole('option', { name: /get funding/ }).waitFor(); await search.press('Enter'); await form.waitFor(); await form.locator('[name=symbol]').press('Escape');
  assert.equal(await form.count(), 0); assert.equal(await launcher.getByRole('option').count(), 1, 'Escape returns to the results');
  await search.fill('watch'); await launcher.getByRole('option', { name: /create watch/ }).waitFor(); await search.press('Enter');
  assert.equal(await page.locator('#question').inputValue(), 'Use create_watch: ');
  assert.equal(lookups.length, 3, 'a tool that is not runnable is never sent to the lookup route');
  assert.equal(asks.length, 0, 'no question was sent to the model at any point');
  console.log('instant lookups: one keystroke for a source without arguments, a form for one with, prompts unchanged for the rest');
} finally { await browser?.close(); server.close(); }
