// Model provider names stay out of what the reader sees (owner, 2026-11-20): the model picker, step lines, errors and
// the usage tooltip name no provider, in new turns and in saved ones, while the picker still switches models and a
// usage-limit message keeps its reset time. The stream below replays the texts the workspace sent before this change.
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { chromium, launchOptions } from './playwright-env.mjs';
import { ROUTE_LABELS } from '../research/provider-fallback.mjs';

const NAME = /\b(?:codex|claude|openai|anthropic|chatgpt|ollama)\b|chatgpt\.com/i;
for (const [route, label] of Object.entries(ROUTE_LABELS)) assert.doesNotMatch(label, NAME, `the ${route} label names no provider`);

const html = await readFile(new URL('../../research/ui/local-workspace.html', import.meta.url), 'utf8');
const js = await readFile(new URL('../../research/ui/chat-workspace.js', import.meta.url), 'utf8');
const events = [
  { type: 'step', text: 'Thinking with Claude API' },
  { type: 'step', text: 'Codex is at its usage limit until Nov 21, 3:00 PM; answering with Claude' },
  { type: 'context_usage', usage: { provider: 'claude', model: 'claude-opus-5-5', input_tokens: 1234, scope: 'cumulative request input, including cached tokens', context_window: 200000 } },
  { type: 'error', text: 'Research could not complete: Codex turn did not complete: You’ve hit your usage limit. Visit https://chatgpt.com/settings/usage to purchase more credits or try again at Nov 21st, 2026 10:32 PM.' },
  { type: 'done' },
];
const server = createServer(async (req, res) => {
  if (req.url === '/chat.js') { res.setHeader('Content-Type', 'text/javascript'); res.end(js); return; }
  if (req.url === '/threads') { res.writeHead(200, { 'Content-Type': 'application/json' }); res.end('{"threads":[]}'); return; }
  if (req.url === '/ask') { for await (const _ of req) {} res.writeHead(200, { 'Content-Type': 'application/x-ndjson' }); res.end(events.map(e => JSON.stringify(e)).join('\n') + '\n'); return; }
  if (req.url === '/' || req.url.startsWith('/?')) { res.writeHead(200, { 'Content-Type': 'text/html' }); res.end(html); return; }
  res.writeHead(404).end();
});
await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
let browser;
try {
  browser = await chromium.launch(launchOptions({ headless: true }));
  const page = await browser.newPage({ viewport: { width: 1100, height: 850 } });
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  const trigger = page.locator('#provider-trigger');
  assert.doesNotMatch(`${await trigger.innerText()} ${await trigger.getAttribute('aria-label')}`, NAME, 'the picker button names no provider');
  await trigger.click();
  const options = page.locator('#provider-options [role="option"]');
  assert.ok(await options.count() >= 2, 'the picker still offers a choice of models');
  assert.doesNotMatch(await page.locator('#provider-options').innerText(), NAME, 'no picker option names a provider');
  await options.nth(1).click();
  assert.equal(await page.locator('#research-provider').inputValue(), 'claude', 'choosing the second option still switches the model');
  assert.doesNotMatch(`${await trigger.innerText()} ${await trigger.getAttribute('aria-label')}`, NAME, 'the picker button names no provider after a switch');

  await page.getByLabel('Research question').fill('What is the BTC funding rate?');
  await page.getByRole('button', { name: 'Send' }).click();
  await page.locator('.error').first().waitFor();
  const shown = await page.locator('body').innerText();
  assert.doesNotMatch(shown, NAME, `the page names no provider:\n${shown.split('\n').filter(l => NAME.test(l)).join('\n')}`);
  assert.match(shown, /usage limit until Nov 21, 3:00 PM/, 'the usage-limit step keeps its reset time');
  assert.match(shown, /Nov 21st, 2026 10:32 PM/, 'the error keeps its reset time');
  assert.doesNotMatch(String(await page.locator('#context-usage').getAttribute('title')), NAME, 'the usage tooltip names no provider');
  assert.match(await page.locator('#context-usage').innerText(), /1,234/, 'the usage count still shows');
  console.log('provider-names-browser: ok');
} finally {
  await browser?.close();
  server.close();
}
