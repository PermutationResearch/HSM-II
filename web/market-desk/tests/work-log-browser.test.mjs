// The work log (2026-11-09, owner: tool rows should read the way T3 Code or omp stream them). A turn shaped like a real one
// (a ranking, a code run making 20 calls, four repeated reads, three plumbing steps, the answer) through the real chat
// client: the code run's calls nest in its row as one live line per tool, nothing is left loading, repeats become one
// row with a count, plumbing (three or more quiet steps in a row) folds into one "N steps" line, a streaming draft shows no
// raw ** markers, and a bold cited figure shows as a figure, not its reference.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { chromium, launchOptions } from './playwright-env.mjs';

const registry = await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js', import.meta.url), 'utf8');
const html = await readFile(new URL('../../research/ui/local-workspace.html', import.meta.url), 'utf8');
const chat = await readFile(new URL('../../research/ui/chat-workspace.js', import.meta.url), 'utf8');
const progress = (id, label, status, tool) => ({ type: 'tool_progress', id, label, status, ...(tool ? { tool } : {}) });
const turn = () => {
  const out = [{ type: 'answer_preview', text: 'Funding is **\uE000% per hour** and **rising' }, progress('rank', 'Ranking the most traded prediction markets', 'running', 'top_prediction_markets'), progress('rank', 'Ranking the most traded prediction markets', 'completed'), progress('code', 'Running the analysis code', 'running', 'run_code')];
  for (let i = 0; i < 20; i++) out.push(progress(`in${i}`, 'run_code → liquidity_check', 'running', 'liquidity_check'));
  const mid = [];
  for (let i = 0; i < 20; i++) out.push(progress(`in${i}`, 'run_code → liquidity_check', i === 7 ? 'failed' : 'done', 'liquidity_check'));
  out.push(progress('code', 'Running the analysis code', 'completed'));
  for (let i = 0; i < 4; i++) out.push(progress(`z${i}`, 'Reading part of an earlier result', 'running', 'zoom_evidence'), progress(`z${i}`, 'Reading part of an earlier result', 'completed'));
  for (const [id, label, tool] of [['p1', 'Checking data coverage', 'check_data'], ['p2', 'Reading the data catalog', 'list_data_catalog'], ['p3', 'Searching Kalshi markets', 'search_kalshi']]) out.push(progress(id, label, 'running', tool), progress(id, label, 'completed'));
  out.push({ type: 'answer', text: 'Hyperliquid BTC funding is **0.00125 (get_funding: current.rate_pct)% per hour**. Aave TVL is $15316095810.42 (protocol_state: tvl_usd), fees were $1689703 (protocol_state: fees_24h_usd) and BTC is $73760.5 (get_macro_board: quotes[9].price).' }, { type: 'done' });
  return [out.slice(0, 24), out.slice(24), mid];
};
let live = null;
const server = createServer(async (req, res) => {
  if (req.url === '/research-registry.js') { res.setHeader('Content-Type', 'text/javascript'); return res.end(registry); }
  if (req.url === '/mcp-app-host.js') { res.setHeader('Content-Type', 'text/javascript'); return res.end(''); }
  if (req.url === '/chat.js') { res.setHeader('Content-Type', 'text/javascript'); return res.end(chat); }
  if (req.url === '/threads') return res.end('{"threads":[]}');
  if (req.url === '/ask') {
    for await (const _ of req);
    res.writeHead(200, { 'content-type': 'application/x-ndjson' });
    const [first, rest] = turn();
    res.write(first.map(e => `${JSON.stringify(e)}\n`).join(''));
    await new Promise(r => { live = r; });
    return res.end(rest.map(e => `${JSON.stringify(e)}\n`).join(''));
  }
  if (!req.url.endsWith('/')) { res.statusCode = 404; return res.end(); }
  res.setHeader('Content-Type', 'text/html'); res.end(html);
});

test('a code run\'s calls nest in its row, nothing stays loading, repeats count and plumbing folds', { timeout: 60_000 }, async () => {
  await new Promise(r => server.listen(0, '127.0.0.1', r));
  const browser = await chromium.launch(launchOptions());
  try {
    const page = await browser.newPage({ viewport: { width: 1200, height: 900 } }); page.setDefaultTimeout(8000);
    await page.goto(`http://127.0.0.1:${server.address().port}/`);
    await page.waitForFunction(() => window.researchUI);
    await page.fill('#question', 'scatter'); await page.press('#question', 'Enter');
    await page.waitForFunction(() => document.querySelector('.code-calls'));
    // The draft is revealed letter by letter (2026-11-12): wait for its sentence before reading the state during the run.
    await page.waitForFunction(() => document.querySelector('[aria-label="Draft answer"] p')?.textContent?.endsWith('rising'));
    const during = await page.evaluate(() => ({ draft: document.querySelector('[aria-label="Draft answer"] p')?.textContent ?? null, masked: document.querySelectorAll('[aria-label="Draft answer"] .draft-num').length, calls: document.querySelector('.code-calls').textContent, spinners: document.querySelectorAll('.code-calls .code-call.running .call-icon.running').length, innerRows: [...document.querySelectorAll('.work-row .work-label')].filter(l => l.textContent.startsWith('run_code')).length }));
    assert.equal(during.draft, 'Funding is % per hour and rising', `the draft shows no raw emphasis markers, even a cut-off one (${during.draft})`);
    assert.equal(during.masked, 1, 'and keeps the masked figure');
    assert.equal(during.innerRows, 0, 'no inner call gets a row of its own');
    assert.equal(during.spinners, 8, 'while running, each live call has its own spinner (the latest eight)');
    assert.match(during.calls, /^12 earlier calls(liquidity_check){8}$/, `older running calls fold into one line (${during.calls})`);
    live();
    await page.waitForSelector('.answer');
    await page.waitForTimeout(200);
    const after = await page.evaluate(() => {
      const feed = [...document.querySelectorAll('#messages .timeline')].at(-1), top = [...feed.querySelectorAll('.desk-activity-group > .work-row')];
      return { calls: feed.querySelector('.code-calls')?.textContent, skeletons: feed.querySelectorAll('.skeleton-slot').length, top: top.map(r => r.querySelector('.work-head').textContent.trim()), fold: [...(feed.querySelector('.work-fold .work-body')?.querySelectorAll('.work-row .work-head') ?? [])].map(h => h.textContent.trim()), answer: feed.querySelector('.answer').textContent, cited: feed.querySelector('.answer strong .cited')?.textContent ?? null };
    });
    assert.equal(after.calls, 'liquidity_check ×20 · 1 failed', 'when done, the line counts the calls and names the failures');
    assert.equal(after.skeletons, 0, 'nothing is left loading');
    assert.ok(after.fold.some(t => /^Reading part of an earlier result · ×4/.test(t)), `four repeated reads are one row with a count (${after.fold})`);
    assert.ok(after.top.some(t => /^4 steps/.test(t)) && after.fold.length === 4, `the plumbing (the reads and three other steps) folds into one line (${after.top})`);
    assert.deepEqual(after.top.slice(0, 2).map(t => t.split(' · ')[0]), ['Ranking the most traded prediction markets', 'Running the analysis code'], 'rows that did visible work stay in place');
    assert.ok(/\$15\.32B/.test(after.answer) && /\$1\.69M/.test(after.answer) && /\$73,760\.50/.test(after.answer), `large figures read as K/M/B while prices keep their digits, grouped from 1,000 (8c1797e33) (${after.answer})`);
    assert.ok(!/get_funding/.test(after.answer) && after.cited === '0.0013' && /0\.0013% per hour/.test(after.answer), `a bold cited figure shows as the figure (${after.answer})`);
  } finally { await browser.close(); server.close(); }
});
