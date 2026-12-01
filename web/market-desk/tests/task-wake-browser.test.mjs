// Results come back (§15, 2026-11-10): a background task that lands after its turn ended wakes the open chat once. The
// chat sends a wake turn (trigger task_event) and shows its answer. Fake workspace server, real chat client.
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { chromium } from '../../company-console/node_modules/playwright/index.mjs';
const html = await readFile(new URL('../../research/ui/local-workspace.html', import.meta.url), 'utf8');
const js = await readFile(new URL('../../research/ui/chat-workspace.js', import.meta.url), 'utf8');
const asks = [], TASK = 'task_5b1c0e9a2d7f';
let thread = null;
const line = o => JSON.stringify(o) + '\n';
const server = createServer(async (req, res) => {
  if (req.url === '/chat.js') { res.setHeader('Content-Type', 'text/javascript'); res.end(js); return; }
  if (req.url === '/ask') {
    let raw = ''; for await (const c of req) raw += c;
    const body = JSON.parse(raw); asks.push(body); thread = body.thread_id;
    res.writeHead(200, { 'Content-Type': 'application/x-ndjson' });
    if (!body.trigger) res.end(line({ type: 'evidence', name: 'start_async_task', data: { kind: 'async_task', task: { id: TASK, kind: 'agent', tool: 'agent', name: 'funding compare', status: 'running', thread_id: body.thread_id, trigger: { kind: 'user_message' }, started_at: Date.now() } } }) + line({ type: 'answer', text: 'Started the subagent.' }) + line({ type: 'done' }));
    else res.end(line({ type: 'answer', text: 'The subagent found BTC above ETH.' }) + line({ type: 'done' }));
    return;
  }
  if (req.url.startsWith(`/task-events?id=${TASK}`)) {
    res.writeHead(200, { 'Content-Type': 'application/x-ndjson' });
    const view = status => ({ id: TASK, kind: 'agent', tool: 'agent', name: 'funding compare', status, thread_id: thread, trigger: { kind: 'user_message' }, started_at: Date.now() - 3000, ...(status === 'done' ? { ms: 3000, result: 'BTC above ETH.' } : {}) });
    res.write(line(view('running'))); await new Promise(r => setTimeout(r, 1200)); res.end(line(view('done'))); return;
  }
  res.writeHead(200, { 'Content-Type': 'text/html', 'Content-Security-Policy': "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'" }); res.end(html);
});
await new Promise(resolve => server.listen(0, '127.0.0.1', resolve)); let browser;
try {
  browser = await chromium.launch({ headless: true, executablePath: process.env.CHROME_BIN || '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome' });
  const page = await browser.newPage({ viewport: { width: 1100, height: 850 } }); await page.goto(`http://127.0.0.1:${server.address().port}/`);
  await page.getByLabel('Research question').fill('Start a subagent comparing BTC and ETH funding.'); await page.getByRole('button', { name: 'Send' }).click();
  await page.getByText('The subagent found BTC above ETH.').waitFor({ timeout: 8000 });
  assert.equal(asks.length, 2, 'one wake turn after the first turn');
  assert.deepEqual([asks[1].trigger, asks[1].thread_id], [{ kind: 'task_event', task_id: TASK }, asks[0].thread_id], 'the wake turn names the task, in the same chat');
  assert.equal(asks[1].question, `Background task ${TASK} (subagent) finished. Tell me what it found.`);
  await new Promise(r => setTimeout(r, 1500));
  assert.equal(asks.length, 2, 'the chat wakes once per task');
  console.log('task wake browser test passed');
} finally { await browser?.close(); await new Promise(resolve => server.close(resolve)); }
