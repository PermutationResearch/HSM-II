// A task card whose status the page cannot reach (the workspace restarted, so its old address answers 404) says so and
// stops counting, instead of showing "Running" with a timer that never ends (2026-11-10: a 0.4 s task showed Running
// for 50 minutes in a tab left open across restarts). Fake workspace server, real chat client.
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { chromium } from '../../company-console/node_modules/playwright/index.mjs';
const html = await readFile(new URL('../../research/ui/local-workspace.html', import.meta.url), 'utf8');
const js = await readFile(process.env.CHAT_JS || new URL('../../research/ui/chat-workspace.js', import.meta.url), 'utf8');
const TASK = 'task_0a1b2c3d4e5f', line = o => JSON.stringify(o) + '\n';
const server = createServer(async (req, res) => {
  if (req.url === '/chat.js') { res.setHeader('Content-Type', 'text/javascript'); res.end(js); return; }
  if (req.url === '/ask') {
    let raw = ''; for await (const c of req) raw += c;
    const body = JSON.parse(raw);
    res.writeHead(200, { 'Content-Type': 'application/x-ndjson' });
    res.end(line({ type: 'evidence', name: 'start_async_task', data: { kind: 'async_task', task: { id: TASK, kind: 'tool', tool: 'get_funding', name: 'ETH Hyperliquid funding', status: 'running', thread_id: body.thread_id, started_at: Date.now() } } }) + line({ type: 'answer', text: 'Started the task.' }) + line({ type: 'done' }));
    return;
  }
  if (req.url.startsWith('/task-events')) { res.writeHead(404).end(); return; }
  res.writeHead(200, { 'Content-Type': 'text/html' }); res.end(html);
});
await new Promise(resolve => server.listen(0, '127.0.0.1', resolve)); let browser;
try {
  browser = await chromium.launch({ headless: true, executablePath: process.env.CHROME_BIN || '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome' });
  const page = await browser.newPage({ viewport: { width: 1100, height: 850 } }); await page.goto(`http://127.0.0.1:${server.address().port}/`);
  await page.getByLabel('Research question').fill('Start a background task that watches ETH funding.'); await page.getByRole('button', { name: 'Send' }).click();
  await page.getByText('Started the task.').waitFor({ timeout: 8000 });
  const row = page.locator(`.task-row[data-task-id="${TASK}"]`).last();
  await page.waitForTimeout(800);
  assert.equal(await row.getAttribute('data-status'), 'unknown', 'an unreachable task is not shown as running');
  assert.equal(await row.locator('.task-state').innerText(), 'Status unavailable · reload');
  const first = await row.locator('.task-elapsed').innerText(); await page.waitForTimeout(2200);
  assert.equal(await row.locator('.task-elapsed').innerText(), first, 'the timer stops');
  console.log('task unreachable browser test passed');
} finally { await browser?.close(); await new Promise(resolve => server.close(resolve)); }
