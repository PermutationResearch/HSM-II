import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { chromium, launchOptions } from './playwright-env.mjs';

const html = await readFile(new URL('../../research/ui/local-workspace.html', import.meta.url), 'utf8');
const js = await readFile(new URL('../../research/ui/chat-workspace.js', import.meta.url), 'utf8');
const id = 'a1504cdd-152e-4544-90ef-fad4f0fc516a';
const local = { id, title: 'Old quote', turns: [{ question: 'Gold?', events: [{ type: 'macro', data: { quotes: [{ price: 42.5 }] } }, { type: 'answer', text: 'Price was 42.5.' }] }] };
const saved = { id, title: 'Old quote', turns: [{ question: 'Gold?', events: [{ type: 'error', text: 'Legacy result withheld: its evidence link was not recorded.' }] }] };
const server = createServer((req, res) => {
  if (req.url === '/chat.js') { res.setHeader('content-type', 'text/javascript'); return res.end(js); }
  if (req.url === '/threads') { res.setHeader('content-type', 'application/json'); return res.end(JSON.stringify({ threads: [saved], errors: [] })); }
  if (req.url?.endsWith('.js')) { res.setHeader('content-type', 'text/javascript'); return res.end(''); }
  res.setHeader('content-type', 'text/html'); res.end(html);
});
await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
let browser;
try {
  browser = await chromium.launch(launchOptions({ headless: true }));
  const page = await browser.newPage();
  await page.addInitScript(data => localStorage.setItem('research-chat-v1', JSON.stringify([data])), local);
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  await page.getByRole('button', { name: 'Old quote' }).click();
  await page.getByText('Legacy result withheld', { exact: false }).waitFor();
  assert.equal(await page.getByText('Price was 42.5.', { exact: false }).count(), 0);
  const persisted = await page.evaluate(() => JSON.parse(localStorage.getItem('research-chat-v1'))[0]);
  assert.ok(JSON.stringify(persisted.legacy_local_turns).includes('42.5'), 'original cached content remains recoverable');
} finally { await browser?.close(); await new Promise(resolve => server.close(resolve)); }
