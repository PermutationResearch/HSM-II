// First minute without a model (2026-11-22): with no model signed in, the welcome says what already works, how to sign
// in a plan app and where to paste a key, and its examples are lookups answered by their one read in under a second;
// a question that needs thought still goes the model's way (here the key dialog, since no model is ready). Once a
// model is ready the panel goes and the usual examples return. Fixture server; real client.
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { chromium, launchOptions } from './playwright-env.mjs';

const html = await readFile(new URL('../../research/ui/local-workspace.html', import.meta.url), 'utf8');
const chat = await readFile(new URL('../../research/ui/chat-workspace.js', import.meta.url), 'utf8');
const registry = await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js', import.meta.url), 'utf8');
const BOOK = { kind: 'backpack_book', source: 'Backpack public depth', symbol: 'ETH_USDC', observed_at: 1795366262, best_bid: 1720, best_ask: 1720.5, bids: [[1720, 3]], asks: [[1720.5, 2]] };
const lookups = [], modelRequests = []; let signedIn = false;
const providers = () => ({ default: 'codex', providers: [
  { id: 'codex', label: 'Codex', kind: 'subscription', ready: signedIn, ...(signedIn ? {} : { why: 'Not signed in: connect it here, or run "codex login" in a terminal' }), sign_in: { command: 'codex login', installed: true } },
  { id: 'claude', label: 'Claude', kind: 'subscription', ready: false, why: 'The claude command was not found on this computer', sign_in: { command: 'claude auth login', installed: false } },
  { id: 'anthropic', label: 'Claude API', kind: 'api', ready: false, why: 'Needs a key', key: 'none', fields: {} }] });
const server = createServer(async (req, res) => {
  const json = (v, status = 200) => { res.statusCode = status; res.setHeader('content-type', 'application/json'); res.end(JSON.stringify(v)); };
  if (req.url === '/chat.js') { res.setHeader('content-type', 'text/javascript'); return res.end(chat); }
  if (req.url === '/research-registry.js') { res.setHeader('content-type', 'text/javascript'); return res.end(registry); }
  if (req.url === '/mcp-app-host.js') { res.setHeader('content-type', 'text/javascript'); return res.end(''); }
  if (req.url === '/threads') return json({ threads: [], errors: [] });
  if (req.url.startsWith('/provider-status')) return json(providers());
  if (req.url === '/lookup') { let b = ''; for await (const c of req) b += c; const body = JSON.parse(b); lookups.push(body);
    return json(body.question === 'ETH order book' ? { matched: true, kind: 'book', name: 'get_backpack_depth', args: { symbol: 'ETH_USDC' }, data: BOOK, evidence_id: 'ev_00000000000000aa', ms: 212, journaled: false, source: 'Backpack public depth', summary: 'ETH on Backpack: best bid 1,720, best ask 1,720.5, spread 0.5.' } : { matched: false }); }
  if (['/ask', '/session-stream'].includes(req.url)) { modelRequests.push(req.url); return json({ error: 'the fixture answers no questions' }, 400); }
  if (req.url === '/' || req.url.startsWith('/?')) { res.writeHead(200, { 'content-type': 'text/html' }); return res.end(html); }
  json({});
});
await new Promise(r => server.listen(0, '127.0.0.1', r)); let browser;
try {
  browser = await chromium.launch(launchOptions({ headless: true }));
  const page = await (await browser.newContext({ viewport: { width: 1100, height: 900 } })).newPage(); page.setDefaultTimeout(6000);
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  const messages = () => page.locator('#messages').innerText(), examples = () => page.locator('#suggestions [data-q]').allInnerTexts();

  // The first screen with no model: what works, the sign-in of the installed plan app only, a key, and lookup examples.
  const panel = page.getByRole('region', { name: 'Connect a model' });
  await panel.waitFor();
  assert.match(await panel.innerText(), /Prices, order books, funding and charts already work without one/);
  assert.deepEqual(await panel.locator('code').allInnerTexts(), ['codex login'], 'only an installed plan app is offered for sign-in');
  assert.deepEqual(await examples(), ['BTC price', 'ETH order book', 'SOL funding'], 'the examples are ones that work now');
  await panel.getByRole('button', { name: 'Paste an API key' }).click();
  const keys = page.getByRole('dialog', { name: 'Connect a model' });
  await keys.waitFor();
  assert.deepEqual(await keys.locator('.sign-in-list code').allInnerTexts(), ['codex login'], 'the key dialog shows the same sign-in');
  await page.keyboard.press('Escape');

  // An example: its read is the answer, with no model and no key.
  const started = Date.now();
  await page.getByRole('button', { name: 'ETH order book' }).click();
  await page.locator('#messages').getByText('without a model call').waitFor();
  assert.ok(Date.now() - started < 3000, `answered in ${Date.now() - started} ms`);
  assert.deepEqual(lookups[0], { question: 'ETH order book' }, 'the question itself is sent; a new chat names no thread');
  assert.match(await messages(), /ETH on Backpack: best bid 1,720, best ask 1,720\.5, spread 0\.5\. Read from Backpack public depth in 212 ms, without a model call\. Evidence ev_00000000000000aa\./);
  assert.equal(await panel.count(), 0, 'the panel gives way to the conversation');
  assert.equal(modelRequests.length, 0, 'no model turn was started');

  // A question that needs a model goes the model's way: with none ready, the key dialog.
  await page.locator('#question').fill('Why is BTC down?'); await page.locator('#question').press('Enter');
  await keys.waitFor();
  assert.equal(lookups.at(-1).question, 'Why is BTC down?');
  assert.equal(lookups.at(-1).thread_id?.length, 36, 'a lookup in an open conversation names it');
  assert.equal((await messages()).match(/without a model call/g).length, 1, 'only the plain lookup was answered by a read');
  await page.keyboard.press('Escape');

  // After signing in, "Check again" removes the panel and the usual examples return.
  await page.getByRole('button', { name: 'New chat' }).click();
  await panel.waitFor();
  signedIn = true;
  await panel.getByRole('button', { name: 'Check again' }).click();
  await panel.waitFor({ state: 'detached' });
  assert.deepEqual(await examples(), ['Unemployment & markets', 'BTC order book', 'Paper signals'], 'the usual examples come back with a model');
  console.log('first minute: lookups answer with no model, the welcome says how to connect one, and steps aside once one is ready');
} finally { await browser?.close(); server.close(); }
