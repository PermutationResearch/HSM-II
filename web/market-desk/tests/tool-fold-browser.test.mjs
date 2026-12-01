// "Used N tools" and the input-usage ring (2026-11-21, after Kokonut's tool-call fold and context meter). A turn with four
// tools of different kinds, their recorded timings and one failure, plus a usage report, through the real chat client:
// the turn's tool rows fold into one closed summary that names how many tools ran, which kinds, how many failed and how
// long they took, and opens to the rows; the composer footer shows a ring filled by the share of the reported window
// with the token count, and switching provider resets it to text.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { chromium, launchOptions } from './playwright-env.mjs';

const registry = await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js', import.meta.url), 'utf8');
const html = await readFile(new URL('../../research/ui/local-workspace.html', import.meta.url), 'utf8');
const chat = await readFile(new URL('../../research/ui/chat-workspace.js', import.meta.url), 'utf8');
const progress = (id, label, status, tool) => ({ type: 'tool_progress', id, label, status, tool });
const timed = (id, label, tool, ms, status = 'done') => [
  progress(id, label, 'running', tool),
  { type: 'tool_timing', data: { duration_ms: ms } },
  progress(id, label, status, tool),
];
const events = [
  ...timed('s', 'Searching the web for funding news', 'web_search', 1200),
  ...timed('r', 'Reading the funding series', 'get_series', 800),
  ...timed('c', 'Running the analysis code', 'run_code', 2000),
  ...timed('k', 'Checking data coverage', 'check_data', 500, 'failed'),
  { type: 'context_usage', usage: { input_tokens: 150000, context_window: 200000, provider: 'codex', scope: 'Request input' } },
  { type: 'answer', text: 'Funding rose this week.' },
  { type: 'done', status: 'finished' },
];
const server = createServer(async (req, res) => {
  if (req.url === '/research-registry.js') { res.setHeader('Content-Type', 'text/javascript'); return res.end(registry); }
  if (req.url === '/mcp-app-host.js') { res.setHeader('Content-Type', 'text/javascript'); return res.end(''); }
  if (req.url === '/chat.js') { res.setHeader('Content-Type', 'text/javascript'); return res.end(chat); }
  if (req.url === '/threads') return res.end('{"threads":[]}');
  if (req.url === '/ask') {
    for await (const _ of req);
    res.writeHead(200, { 'content-type': 'application/x-ndjson' });
    return res.end(events.map(e => `${JSON.stringify(e)}\n`).join(''));
  }
  if (!req.url.endsWith('/')) { res.statusCode = 404; return res.end(); }
  res.setHeader('Content-Type', 'text/html'); res.end(html);
});

test('a turn\'s tools fold into one "Used N tools" summary and the footer shows a usage ring', { timeout: 60_000 }, async () => {
  await new Promise(r => server.listen(0, '127.0.0.1', r));
  const browser = await chromium.launch(launchOptions());
  try {
    const page = await browser.newPage({ viewport: { width: 1200, height: 900 } }); page.setDefaultTimeout(8000);
    await page.goto(`http://127.0.0.1:${server.address().port}/`);
    await page.waitForFunction(() => window.researchUI);
    await page.fill('#question', 'funding'); await page.press('#question', 'Enter');
    await page.waitForSelector('.answer');
    await page.waitForSelector('.desk-fold-summary');
    const fold = await page.evaluate(() => {
      const feed = [...document.querySelectorAll('#messages .timeline')].at(-1);
      const groups = feed.querySelectorAll(':scope > .desk-activity-group');
      const summary = groups[0]?.querySelector(':scope > .desk-fold-summary');
      return {
        groups: groups.length,
        open: groups[0]?.open,
        text: summary?.querySelector('.desk-fold-text')?.textContent,
        failed: summary?.querySelector('.desk-fold-failed')?.textContent ?? null,
        time: summary?.querySelector('.desk-fold-time')?.textContent ?? null,
        kinds: [...(summary?.querySelectorAll('.desk-fold-icon') ?? [])].map(icon => [...icon.classList].find(c => c.startsWith('is-'))),
      };
    });
    assert.equal(fold.groups, 1, 'the turn has one fold');
    assert.equal(fold.open, false, 'it starts closed');
    assert.equal(fold.text, 'Used 4 tools', `it counts the tools that ran (${fold.text})`);
    assert.equal(fold.failed, '1 failed', 'it says how many failed');
    assert.equal(fold.time, '4.5 s', `it adds up the recorded timings (${fold.time})`);
    assert.deepEqual(fold.kinds, ['is-search', 'is-read', 'is-code'], `an icon per kind of tool, at most three (${fold.kinds})`);

    await page.click('.desk-fold-summary');
    const opened = await page.evaluate(() => ({
      labels: [...document.querySelectorAll('.desk-activity-group > .work-row .work-label')].map(label => label.textContent),
      nested: document.querySelectorAll('.desk-activity-group .work-fold').length,
    }));
    assert.ok(opened.labels.includes('Searching the web for funding news') && opened.labels.includes('Checking data coverage'), `opening it shows the rows themselves (${opened.labels})`);
    assert.equal(opened.nested, 0, 'not a second "N steps" fold inside the first');

    const usage = await page.evaluate(() => {
      const place = document.querySelector('#context-usage');
      return { text: place.textContent, level: place.dataset.level ?? null, fill: place.querySelector('.usage-fill')?.getAttribute('stroke-dasharray') ?? null };
    });
    assert.equal(usage.text, '150,000 input tokens · 75% of window', `the footer names the tokens and the share (${usage.text})`);
    assert.equal(usage.fill, '75.0 100', 'the ring is filled by the share of the window');
    assert.equal(usage.level, 'mid', 'and coloured by how full it is');

    await page.evaluate(() => document.querySelector('#research-provider')?.dispatchEvent(new Event('change')));
    const reset = await page.evaluate(() => ({ text: document.querySelector('#context-usage').textContent, ring: Boolean(document.querySelector('#context-usage .usage-ring')) }));
    assert.deepEqual(reset, { text: 'Input usage unavailable', ring: false }, 'switching provider resets it to text');
  } finally { await browser.close(); server.close(); }
});
