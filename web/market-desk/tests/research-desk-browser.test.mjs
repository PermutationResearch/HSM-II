// Real chat/registry, deterministic source fixtures. Exercises the evidence portal through the UI.
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { chromium, launchOptions } from './playwright-env.mjs';

const [html, script, registry] = await Promise.all([
  readFile(process.env.RESEARCH_DESK_HTML || new URL('../../research/ui/local-workspace.html', import.meta.url), 'utf8'),
  readFile(process.env.RESEARCH_CHAT_SCRIPT || new URL('../../research/ui/chat-workspace.js', import.meta.url), 'utf8'),
  readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js', import.meta.url), 'utf8'),
]);
const requests = [], threads = new Map();
const now = 1794136000;
function events(index) {
  const amount = index === 1 ? 100 : 200;
  return [
    { type: 'tool_progress', id: `interest-${index}`, tool: 'get_perp_open_interest', label: 'Reading open interest', status: 'running' },
    { type: 'tool_progress', id: `interest-${index}`, label: 'Reading open interest', status: 'completed' },
    { type: 'evidence', name: 'get_perp_open_interest', data: {
      kind: 'perp_open_interest', title: `BTC snapshot ${index}`, venue: 'hyperliquid', symbol: 'BTC',
      source: 'Recorded fixture', observed_at: now + index, open_interest: amount,
      note: `Snapshot ${index} is one-sided open interest, not a position recommendation.`,
    } },
    { type: 'evidence_ref', name: 'get_perp_open_interest', evidence_id: `ev_${String(index).repeat(16)}` },
    ...(index === 1 ? [{ type: 'visual_data', data: {
      kind: 'data_grid', title: 'Recorded markets', source: 'Recorded fixture', unit: '',
      grid: { columns: [{ key: 'symbol', label: 'Symbol' }, { key: 'interest', label: 'Open interest' }],
        records: [{ symbol: 'BTC', interest: 100 }, { symbol: 'ETH', interest: 90 }, ...Array.from({ length: 10 }, (_, i) => ({ symbol: `OTHER${i}`, interest: i }))] },
    } }] : []),
    { type: 'answer', text: `Snapshot ${index} has ${amount} (get_perp_open_interest: open_interest) BTC of open interest.` },
    { type: 'done' },
  ];
}
const server = createServer(async (req, res) => {
  if (req.url === '/chat.js') { res.setHeader('content-type', 'text/javascript'); return res.end(script); }
  if (req.url === '/research-registry.js') { res.setHeader('content-type', 'text/javascript'); return res.end(registry); }
  if (req.url === '/mcp-app-host.js') { res.setHeader('content-type', 'text/javascript'); return res.end(''); }
  if (req.url === '/threads') { res.setHeader('content-type', 'application/json'); return res.end(JSON.stringify({ threads: [...threads.values()], errors: [] })); }
  if (req.url === '/desk-state') { res.setHeader('content-type', 'application/json'); return res.end('{"unseen_alerts":1}'); }
  if (req.url === '/ask') {
    let raw = ''; for await (const chunk of req) raw += chunk;
    const request = JSON.parse(raw); requests.push(request);
    const result = events(request.question.includes('second') ? 2 : 1);
    const chat = threads.get(request.thread_id) || { id: request.thread_id, title: request.question, turns: [] };
    const persisted = result.filter(event => !['done', 'evidence_ref'].includes(event.type));
    persisted.find(event => event.type === 'evidence').evidence_id = result.find(event => event.type === 'evidence_ref').evidence_id;
    chat.turns.push({ question: request.question, events: persisted }); threads.set(chat.id, chat);
    res.writeHead(200, { 'content-type': 'application/x-ndjson' });
    return res.end(result.map(event => JSON.stringify(event)).join('\n') + '\n');
  }
  res.setHeader('content-type', 'text/html'); res.end(html);
});
await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
let browser;
try {
  browser = await chromium.launch(launchOptions({ headless: true }));
  const page = await browser.newPage({ viewport: { width: 1440, height: 980 } });
  page.setDefaultTimeout(6000);
  const errors = []; page.on('pageerror', error => { errors.push(error.message); console.error('browser error:', error.message); });
  page.on('console', message => { if (message.type() === 'error') console.error('browser console:', message.text().slice(0,500)); });
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  const pane = page.getByRole('complementary', { name: 'Research evidence' });
  assert.equal(await pane.isVisible(), true, 'the evidence desk is present before a turn');
  await page.getByRole('button', { name: 'Desk: 1 alert', exact: true }).waitFor();
  const ask = async question => {
    await page.getByLabel('Research question', { exact: true }).fill(question);
    await page.getByRole('button', { name: 'Send', exact: true }).click();
    await page.waitForFunction(() => !document.querySelector('#send').hidden);
  };
  await ask('Read the first BTC snapshot');
  assert.equal(await pane.locator('.desk-record').count(), 2, 'the pane contains each result once');
  assert.equal(await page.locator('#messages .evidence-card').count(), 0, 'the transcript links to the original mounted evidence');
  await page.waitForFunction(() => document.querySelector('.desk-evidence-content input[aria-label="Filter data grid"]'));
  await pane.getByLabel('Filter data grid').fill('ETH');
  assert.equal(await pane.locator('tbody tr').count(), 1, 'the moved registry retains its interactive filter');
  await pane.getByLabel('Selected evidence').selectOption({ label: 'Q1 · BTC snapshot 1' });
  await pane.getByRole('button', { name: 'Pin', exact: true }).click();
  await ask('Read the second BTC snapshot');
  assert.equal(await pane.getByLabel('Selected evidence').inputValue(), '0:2', 'a new turn does not replace pinned evidence');
  await pane.getByRole('tab', { name: 'Sources', exact: true }).click();
  await pane.getByText('ev_1111111111111111', { exact: true }).waitFor();
  assert.equal(requests[1].ui_state.items[0].evidence_id, 'ev_1111111111111111', 'the model still receives evidence handles');

  // Identical tool and field in two turns must reveal the source of the clicked answer.
  await page.locator('.answer .cited').last().click();
  assert.equal(await pane.getByLabel('Selected evidence').inputValue(), '1:2');
  await pane.getByRole('tab', { name: 'Method', exact: true }).click();
  await pane.getByText('Snapshot 2 is one-sided open interest, not a position recommendation.', { exact: true }).waitFor();
  await page.locator('.answer .cited').first().click();
  assert.equal(await pane.getByLabel('Selected evidence').inputValue(), '0:2');
  await page.getByRole('button', { name: 'Switch to light theme' }).click();
  assert.equal(await page.locator('html').getAttribute('data-theme'), 'light');

  await page.reload();
  await page.getByRole('button', { name: 'Read the first BTC snapshot', exact: true }).click();
  await pane.getByLabel('Selected evidence').selectOption({ label: 'Q1 · BTC snapshot 1' });
  assert.equal(await pane.getByRole('button', { name: 'Unpin', exact: true }).getAttribute('aria-pressed'), 'true', 'pin selection survives replay');
  assert.equal(await pane.locator('.desk-record').count(), 3, 'journal replay retains all evidence without duplicates');
  await pane.getByRole('tab', { name: 'Sources', exact: true }).focus();
  await page.keyboard.press('ArrowRight');
  assert.equal(await pane.getByRole('tab', { name: 'Method', exact: true }).getAttribute('aria-selected'), 'true');

  for (const width of [1000, 768, 390, 320]) {
    await page.setViewportSize({ width, height: 900 });
    if (width <= 900) {
      await page.getByRole('button', { name: 'Evidence · 3', exact: true }).click();
      assert.equal(await pane.isVisible(), true, 'mobile evidence remains available');
    }
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth + 1), false, `no horizontal overflow at ${width}px`);
    if (width <= 900) {
      await page.getByRole('button', { name: 'Conversation', exact: true }).click();
      assert.equal(await page.getByLabel('Research question', { exact: true }).isVisible(), true);
      assert.equal(await page.getByRole('button', { name: 'Desk: 1 alert', exact: true }).isVisible(), true, 'watch alerts remain visible on mobile');
    }
  }
  await page.setViewportSize({ width: 1440, height: 980 });
  if (process.env.RESEARCH_DESK_SCREENSHOT) await page.screenshot({ path: process.env.RESEARCH_DESK_SCREENSHOT });
  await page.getByRole('button', { name: /New chat/ }).click();
  assert.equal(await pane.locator('.desk-record').count(), 0, 'new conversations clear previous evidence');
  assert.equal(await pane.getByRole('button', { name: 'Pin', exact: true }).isDisabled(), true);
  assert.deepEqual(errors, []);
  console.log('research desk: interactive mounts, pinned evidence, turn-scoped citations, journal replay, themes, keyboard and mobile passed');
} finally {
  await browser?.close();
  await new Promise(resolve => server.close(resolve));
}
