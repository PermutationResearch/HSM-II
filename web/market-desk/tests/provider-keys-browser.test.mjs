// API keys in the page (2026-11-18): on a desk with nothing ready the picker says so and asking opens the key form;
// saving a key adds its provider to the picker at once and selects it; the key field is a password field that is
// emptied after saving; removing the key takes the provider away again. Fixture server; real client. The key typed
// here is a made-up test value, and the fixture checks it arrives exactly once.
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { chromium, launchOptions } from './playwright-env.mjs';

const html = await readFile(new URL('../../research/ui/local-workspace.html', import.meta.url), 'utf8');
const chat = await readFile(new URL('../../research/ui/chat-workspace.js', import.meta.url), 'utf8');
const registry = await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js', import.meta.url), 'utf8');
const TEST_KEY = 'test-key-not-real-0123456789';
const state = { openai: { key: 'none', fields: { base_url: '', model: '' } }, anthropic: { key: 'none' } };
const status = () => { const ready = id => id === 'openai' && state.openai.key === 'stored'; return { default: ready('openai') ? 'openai' : 'codex', providers: [
  { id: 'codex', label: 'Codex', kind: 'subscription', ready: false, why: 'The codex command was not found on this computer' },
  { id: 'claude', label: 'Claude', kind: 'subscription', ready: false, why: 'The claude command was not found on this computer' },
  { id: 'anthropic', label: 'Claude API', kind: 'api', ready: false, why: 'The Claude API provider needs @anthropic-ai/sdk installed', key: state.anthropic.key, fields: {} },
  { id: 'openai', label: 'OpenAI-compatible', kind: 'api', ready: ready('openai'), ...(ready('openai') ? {} : { why: 'Set the server address and model' }), key: state.openai.key, fields: state.openai.fields }] }; };
const saves = [], asks = [];
const server = createServer(async (req, res) => {
  const json = (v, code = 200) => { res.statusCode = code; res.setHeader('content-type', 'application/json'); res.end(JSON.stringify(v)); };
  const body = async () => { let b = ''; for await (const c of req) b += c; return JSON.parse(b); };
  if (req.url === '/chat.js') { res.setHeader('content-type', 'text/javascript'); return res.end(chat); }
  if (req.url === '/research-registry.js') { res.setHeader('content-type', 'text/javascript'); return res.end(registry); }
  if (req.url === '/mcp-app-host.js') { res.setHeader('content-type', 'text/javascript'); return res.end(''); }
  if (req.url === '/threads') return json({ threads: [], errors: [] });
  if (req.url === '/provider-status') return json(status());
  if (req.url === '/provider-settings') { const b = await body(); saves.push(b); if (b.provider === 'openai' && !b.base_url) return json({ error: 'OpenAI-compatible also needs its base url' }, 400); state[b.provider] = { key: b.key ? 'stored' : state[b.provider].key, fields: b.provider === 'openai' ? { base_url: b.base_url, model: b.model } : undefined }; return json(status()); }
  if (req.url === '/provider-settings-clear') { const b = await body(); state[b.provider] = { key: 'none', fields: b.provider === 'openai' ? { base_url: '', model: '' } : undefined }; return json(status()); }
  if (req.url === '/ask') { asks.push(await body()); return json({ error: 'the fixture answers no questions' }, 400); }
  if (req.url === '/') { res.writeHead(200, { 'content-type': 'text/html' }); return res.end(html); }
  json({});
});
await new Promise(r => server.listen(0, '127.0.0.1', r)); let browser;
try {
  browser = await chromium.launch(launchOptions({ headless: true }));
  const page = await (await browser.newContext({ viewport: { width: 1100, height: 900 } })).newPage(); page.setDefaultTimeout(6000);
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  const trigger = page.locator('#provider-trigger'), dialog = page.getByRole('dialog', { name: 'Connect a model' });
  await page.locator('#provider-label', { hasText: 'Add a key' }).waitFor();
  assert.equal(await page.locator('#provider-options [role=option]').count(), 0, 'providers that cannot run here are not offered');

  // Asking with nothing ready opens the key form instead of sending a question that cannot be answered.
  await page.locator('#question').fill('What is BTC funding?'); await page.locator('#question').press('Enter');
  await dialog.waitFor();
  assert.equal(asks.length, 0, 'no question was sent');
  const openai = dialog.getByRole('form', { name: 'OpenAI-compatible' }), key = openai.locator('[name=key]');
  assert.equal(await key.getAttribute('type'), 'password', 'the key is typed into a password field');
  assert.match(await openai.locator('small').first().innerText(), /Set the server address and model\. No key saved\./);
  assert.match(await dialog.getByRole('form', { name: 'Claude API' }).locator('small').first().innerText(), /@anthropic-ai\/sdk/, 'what is missing is said in the form');

  // A refused save keeps the form open and says why.
  await key.fill(TEST_KEY); await key.press('Enter');
  await openai.getByRole('status').getByText('also needs its base url').waitFor();
  assert.equal(await key.inputValue(), TEST_KEY, 'a refused save keeps what was typed, so only the missing field needs fixing');
  // A complete save: the provider is in the picker and selected, and the key field is empty again.
  await openai.locator('[name=base_url]').fill('http://127.0.0.1:1234/v1'); await openai.locator('[name=model]').fill('local-model'); await key.press('Enter');
  await page.locator('#provider-label', { hasText: 'OpenAI-compatible' }).waitFor();
  assert.deepEqual(saves.at(-1), { provider: 'openai', base_url: 'http://127.0.0.1:1234/v1', model: 'local-model', key: TEST_KEY });
  assert.equal(await page.locator('#research-provider').inputValue(), 'openai');
  const saved = dialog.getByRole('form', { name: 'OpenAI-compatible' });
  assert.equal(await saved.locator('[name=key]').inputValue(), '', 'the key is not kept in the page');
  assert.equal(await saved.locator('[name=key]').getAttribute('placeholder'), 'Leave empty to keep the saved key');
  assert.match(await saved.locator('small').first().innerText(), /Ready\. A key is saved on this computer\./);
  assert.equal((await page.content()).includes(TEST_KEY), false, 'the key is nowhere in the page after saving');

  // Changing only the model sends no key; then a question goes to the new provider.
  await saved.locator('[name=model]').fill('other-model'); await saved.locator('[name=model]').press('Enter');
  for (let i = 0; i < 60 && saves.length < 3; i++) await page.waitForTimeout(50);
  assert.deepEqual(saves.at(-1), { provider: 'openai', base_url: 'http://127.0.0.1:1234/v1', model: 'other-model' }, 'a save that names no key keeps the stored one');
  await dialog.getByRole('button', { name: 'Done' }).click(); assert.equal(await dialog.count(), 0);
  await page.locator('#question').fill('What is BTC funding?'); await page.locator('#question').press('Enter');
  for (let i = 0; i < 60 && !asks.length; i++) await page.waitForTimeout(50);
  assert.equal(asks[0]?.provider, 'openai', 'the question is sent to the key provider');

  // Removing the key takes the provider out of the picker.
  await trigger.click(); await page.getByRole('button', { name: 'Connect a model…' }).click(); await dialog.waitFor();
  await dialog.getByRole('form', { name: 'OpenAI-compatible' }).getByRole('button', { name: 'Remove' }).click();
  await page.locator('#provider-label', { hasText: 'Add a key' }).waitFor();
  assert.equal(await page.locator('#provider-options [data-provider=openai]').count(), 0);
  console.log('provider keys: nothing ready opens the form, a saved key adds and selects its provider, the key never stays in the page');
} finally { await browser?.close(); server.close(); }
