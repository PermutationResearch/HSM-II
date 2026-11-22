// Plain lookups in the page (2026-11-22): with no model signed in, the "BTC order book" example is answered by its one
// read in under a second instead of a failed model turn; a question that needs thought still goes the model's way
// (here the key dialog, since no model is ready). Fixture server; real client.
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { chromium, launchOptions } from './playwright-env.mjs';

const html = await readFile(new URL('../../research/ui/local-workspace.html', import.meta.url), 'utf8');
const chat = await readFile(new URL('../../research/ui/chat-workspace.js', import.meta.url), 'utf8');
const registry = await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js', import.meta.url), 'utf8');
const BOOK = { kind: 'backpack_book', source: 'Backpack public depth', symbol: 'BTC_USDC', observed_at: 1795366262, best_bid: 61000, best_ask: 61010, bids: [[61000, 0.5]], asks: [[61010, 0.4]] };
const lookups = [], modelRequests = [];
const server = createServer(async (req, res) => {
  const json = (v, status = 200) => { res.statusCode = status; res.setHeader('content-type', 'application/json'); res.end(JSON.stringify(v)); };
  if (req.url === '/chat.js') { res.setHeader('content-type', 'text/javascript'); return res.end(chat); }
  if (req.url === '/research-registry.js') { res.setHeader('content-type', 'text/javascript'); return res.end(registry); }
  if (req.url === '/mcp-app-host.js') { res.setHeader('content-type', 'text/javascript'); return res.end(''); }
  if (req.url === '/threads') return json({ threads: [], errors: [] });
  if (req.url === '/provider-status') return json({ default: 'codex', providers: [{ id: 'codex', label: 'Codex', kind: 'subscription', ready: false, why: 'Not signed in' }, { id: 'anthropic', label: 'Claude API', kind: 'api', ready: false, why: 'Needs a key', key: 'none', fields: {} }] });
  if (req.url === '/lookup') { let b = ''; for await (const c of req) b += c; const body = JSON.parse(b); lookups.push(body);
    return json(body.question === 'Show me the BTC order book.' ? { matched: true, kind: 'book', name: 'get_backpack_depth', args: { symbol: 'BTC_USDC' }, data: BOOK, evidence_id: 'ev_00000000000000aa', ms: 212, journaled: false, source: 'Backpack public depth' } : { matched: false }); }
  if (['/ask', '/session-stream'].includes(req.url)) { modelRequests.push(req.url); return json({ error: 'the fixture answers no questions' }, 400); }
  if (req.url === '/' || req.url.startsWith('/?')) { res.writeHead(200, { 'content-type': 'text/html' }); return res.end(html); }
  json({});
});
await new Promise(r => server.listen(0, '127.0.0.1', r)); let browser;
try {
  browser = await chromium.launch(launchOptions({ headless: true }));
  const page = await (await browser.newContext({ viewport: { width: 1100, height: 900 } })).newPage(); page.setDefaultTimeout(6000);
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  const messages = () => page.locator('#messages').innerText();

  // The example button, with no model ready: its read is shown as the answer, without a model and without the key dialog.
  const started = Date.now();
  await page.getByRole('button', { name: 'BTC order book' }).click();
  await page.locator('#messages').getByText('without a model call').waitFor();
  assert.ok(Date.now() - started < 3000, `answered in ${Date.now() - started} ms`);
  assert.deepEqual(lookups[0], { question: 'Show me the BTC order book.' }, 'the question itself is sent; a new chat names no thread');
  assert.match(await messages(), /Show me the BTC order book\./, 'the question is shown as the prompt');
  assert.match(await messages(), /Read from Backpack public depth in 212 ms, without a model call\. Evidence ev_00000000000000aa\./);
  assert.equal(await page.getByRole('dialog', { name: 'API keys' }).count(), 0, 'no key is asked for to read public data');
  assert.equal(modelRequests.length, 0, 'no model turn was started');

  // A question that needs a model is checked, refused as a plain lookup, and then goes the model's way: with no model
  // ready, that is the key dialog.
  await page.locator('#question').fill('Why is BTC down?'); await page.locator('#question').press('Enter');
  await page.getByRole('dialog', { name: 'API keys' }).waitFor();
  assert.deepEqual(lookups.at(-1).question, 'Why is BTC down?');
  assert.equal(lookups.at(-1).thread_id?.length, 36, 'a lookup in an open conversation names it');
  assert.equal((await messages()).match(/without a model call/g).length, 1, 'only the plain lookup was answered by a read');
  console.log('plain lookups: the example answers from its read with no model; other questions still go to the model');
} finally { await browser?.close(); server.close(); }
