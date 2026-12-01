// Ideas, memory, run_code, source health, the launcher and the new card tools, each through its public functions with
// fakes at the external seams.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { createIdeaDesk } from '../../research/core/idea-desk.mjs';
import { createMemoryDesk } from '../../research/core/memory-desk.mjs';
import { createCodeRunner } from '../../research/core/code-runner.mjs';
import { createSourceHealth } from '../../research/core/source-health.mjs';
import { createLauncher, score } from '../../research/core/launcher.mjs';
import { createResearchCards } from '../../research/core/research-cards.mjs';

const NOW = Date.UTC(2026, 10, 8, 12);
const temp = t => { const home = mkdtempSync(join(tmpdir(), 'desk-')); t.after(() => rmSync(home, { recursive: true, force: true })); return home; };

test('propose_ideas: a funding spread with size behind it, a lending gap; a failing scanner is reported; nothing saved', async t => {
  const home = temp(t);
  const ideas = createIdeaDesk({ home, now: () => NOW, research: { list: () => ({ hypotheses: [] }) }, price: async () => 100,
    scanners: {
      predictedFundings: async () => [{ coin: 'ETH', venues: [{ venue: 'Hyperliquid', annualized: 0.25 }, { venue: 'Binance', annualized: 0.05 }] }, { coin: 'TINY', venues: [{ venue: 'Hyperliquid', annualized: 3 }, { venue: 'Binance', annualized: 0 }] }],
      contexts: async () => [{ coin: 'ETH', open_interest_usd: 9e8, funding_hourly: 0.00003 }, { coin: 'TINY', open_interest_usd: 1e5, funding_hourly: 0.002 }],
      lending: async () => ({ asset: 'USDC', rows: [{ protocol: 'Aave v3', usable: true, supply_apy: 0.03 }], best_supply: { protocol: 'Morpho', chain: 'ethereum', supply_apy: 0.07, market: '0x1', collateral: 'WBTC' } }),
      divergence: async () => { throw new Error('Kalshi rate limit reached'); }, topPrediction: async () => ({ polymarket: { events: [] } }) } });
  t.after(() => ideas.close());
  const r = await ideas.proposeIdeas({});
  assert.deepEqual(r.ideas.map(i => i.kind), ['funding_spread', 'funding_extreme', 'lending_gap']);
  assert.match(r.ideas[0].title, /^ETH funding/, 'a coin with no size behind it is skipped');
  assert.ok(r.ideas.every(i => i.test?.tool && i.invalidation), 'every candidate says how to test it and what would make it wrong');
  assert.deepEqual(r.errors, [{ scanner: 'divergence', error: 'Kalshi rate limit reached' }]);
  assert.equal((await ideas.listIdeas()).ideas.length, 0);
});

test('a saved idea is tracked from an entry price and its decay check reads the move in its direction', async t => {
  const home = temp(t);
  let px = 100;
  const ideas = createIdeaDesk({ home, now: () => NOW, research: { list: () => ({ hypotheses: [] }) }, price: async () => px, scanners: {} });
  t.after(() => ideas.close());
  const { idea } = await ideas.ideaCard({ selection: 'short SOL into the unlock', size_class: 'small', horizon_hours: 168, title: 'SOL down after unlock', thesis: 'Supply overhang into the unlock should weigh on price.', invalidation: 'Price holds above entry a week after.', evidence: [{ tool: 'get_series', evidence_id: 'ev_0000000000000001' }] });
  await ideas.trackIdea({ id: idea.id, asset: 'SOL', direction: 'down' });
  px = 90;
  const d = await ideas.decayCheck({ id: idea.id });
  assert.equal(d.checks[0].move_pct, 10, 'a 10% fall is +10% for a down idea');
  assert.equal(d.verdict, 'holding');
  px = 110;
  assert.equal((await ideas.decayCheck({ id: idea.id })).verdict, 'moving against');
  await assert.rejects(ideas.ideaCard({ title: 'x', thesis: 'short' }), /thesis must be/);
});

test('recall_runs finds tool runs across saved conversations; a pin is frozen and checked intact; desk_state counts', async t => {
  const home = temp(t), chats = join(home, 'research-chats');
  mkdirSync(chats, { recursive: true });
  const thread = '11111111-2222-4333-8444-555555555555', db = new DatabaseSync(join(chats, `${thread}.sqlite`));
  db.exec('CREATE TABLE messages (i INTEGER PRIMARY KEY, kind TEXT NOT NULL, text TEXT NOT NULL, size INTEGER NOT NULL, date TEXT NOT NULL, entry INTEGER)');
  const add = (i, kind, text) => db.prepare('INSERT INTO messages VALUES (?, ?, ?, ?, ?, NULL)').run(i, kind, text, text.length, '2026-11-07T10:00:00.000Z');
  add(1, 'user', 'What is BTC funding?');
  add(2, 'tool', JSON.stringify({ name: 'get_funding', args: { symbol: 'BTC' }, payload: { kind: 'perp_funding', symbol: 'BTC', current: { rate: 0.0000125 } } }));
  add(3, 'user', 'And ETH open interest?');
  add(4, 'tool', JSON.stringify({ name: 'get_open_interest', args: { symbol: 'ETH' }, payload: { kind: 'perp_open_interest' } }));
  db.close();
  const memory = createMemoryDesk({ home, now: () => NOW, summaries: () => ({ series: 2, active_watches: 1 }) });
  t.after(() => memory.close());
  const r = memory.recallRuns({ query: 'btc funding' });
  assert.deepEqual(r.runs.map(x => [x.tool, x.message, x.question]), [['get_funding', 2, 'What is BTC funding?']]);
  assert.equal(memory.recallRuns({ tool: 'get_open_interest' }).runs[0].args.symbol, 'ETH');
  const { pin } = memory.pinEvidence({ thread_id: thread, message: 2, note: 'baseline' });
  const read = memory.readPin({ id: pin.id });
  assert.equal(read.intact, true);
  assert.equal(read.payload.current.rate, 0.0000125);
  assert.throws(() => memory.pinEvidence({ thread_id: thread, message: 1 }), /not a tool run/);
  // A database outside research-chats with the same shape cannot be reached by a crafted thread id.
  const outside = new DatabaseSync(join(home, 'outside.sqlite'));
  outside.exec('CREATE TABLE messages (i INTEGER PRIMARY KEY, kind TEXT NOT NULL, text TEXT NOT NULL, size INTEGER NOT NULL, date TEXT NOT NULL, entry INTEGER)');
  outside.prepare("INSERT INTO messages VALUES (1, 'tool', ?, 2, '2026-11-07T10:00:00.000Z', NULL)").run(JSON.stringify({ name: 'x', payload: {} }));
  outside.close();
  assert.throws(() => memory.pinEvidence({ thread_id: '../outside', message: 1 }), /No saved conversation/);
  assert.deepEqual([memory.deskState().series, memory.deskState().pins, memory.deskState().conversations], [2, 1, 1]);
});

test('run_code calls only read-only tools, keeps budgets, returns receipts, and cannot read files even after leaving its vm', async () => {
  const code = createCodeRunner({ runTool: async (name, args) => ({ rows: [1, 2, 3], args }), readOnlyTools: () => ['get_series', 'run_code'] });
  const ok = await code.runCode({ code: "const a = await tool('get_series', {asset:'BTC'}); log('n', a.rows.length); return a.rows.reduce((x, y) => x + y, 0);" });
  assert.deepEqual([ok.ok, ok.result, ok.logs, ok.receipts.map(r => [r.tool, r.ok])], [true, 6, ['n 3'], [['get_series', true]]]);
  const denied = await code.runCode({ code: "return await tool('create_watch', {});" });
  assert.match(denied.error, /not a read-only research tool/);
  assert.match((await code.runCode({ code: "return await tool('run_code', {code:'1'});" })).error, /not a read-only/, 'run_code cannot call itself');
  const budget = await code.runCode({ code: "for (let i = 0; i < 5; i++) await tool('get_series', {i}); return 1;", max_calls: 2 });
  assert.match(budget.error, /budget of 2 spent/);
  const slow = await code.runCode({ code: 'while (true) {}', timeout_ms: 1500 });
  assert.equal(slow.ok, false);
  const escape = await code.runCode({ code: "const p = log.constructor('return process')(); const tryIt = f => { try { f(); return 'allowed'; } catch (e) { return e.code; } }; return [tryIt(() => p.getBuiltinModule('fs').readFileSync('/etc/hosts')), tryIt(() => p.getBuiltinModule('fs').writeFileSync('/tmp/research-escape', '1')), tryIt(() => p.getBuiltinModule('child_process').execSync('id')), Object.keys(p.env).filter(k => k !== '__CF_USER_TEXT_ENCODING').length];" });
  assert.deepEqual(escape.result, ['ERR_ACCESS_DENIED', 'ERR_ACCESS_DENIED', 'ERR_ACCESS_DENIED', 0]);
});

test('source health: ok, slow and failed with when each last worked', async t => {
  const home = temp(t);
  let clock = NOW, fail = false;
  const health = createSourceHealth({ home, now: () => clock, slowMs: 50, timeoutMs: 500, probes: { fast: async () => 1, slow: () => new Promise(r => setTimeout(r, 80)), flaky: async () => { if (fail) throw new Error('HTTP 503'); return 1; } } });
  t.after(() => health.close());
  const first = await health.check();
  assert.deepEqual(first.summary, { ok: 2, slow: 1, failed: 0 });
  fail = true; clock += 3600_000;
  const second = await health.check();
  const flaky = second.sources.find(s => s.source === 'flaky');
  assert.deepEqual([flaky.status, flaky.error, flaky.last_ok_at], ['failed', 'HTTP 503', Math.floor(NOW / 1000)]);
  assert.equal(second.sources[0].source, 'flaky', 'failures first');
});

test('launcher ranks name matches first and every hit says what selecting it does', () => {
  assert.ok(score('funding', 'get funding', 'Read perpetual funding') > score('funding', 'basis check', 'mark vs spot and funding'));
  assert.equal(score('zzz', 'get funding'), 0);
  const l = createLauncher({ tools: () => [{ name: 'get_funding', description: 'Read perpetual funding. More.' }, { name: 'basis_check', description: 'Perp vs spot and funding.' }], collections: () => [{ type: 'dashboard', id: 'Macro', title: 'Macro', detail: '3 cards', action: { tool: 'list_cards' } }] });
  const r = l.search({ query: 'funding' });
  assert.deepEqual(r.results.map(x => x.id), ['get_funding', 'basis_check']);
  assert.equal(r.results[0].detail, 'Read perpetual funding.');
  assert.ok(r.results.every(x => x.action));
  assert.equal(l.search({ query: 'macro' }).results[0].type, 'dashboard');
});

test('card tools: remove and move are new versions, dashboards list in order, and a published dashboard is one escaped offline file', async t => {
  const home = temp(t);
  const runTool = async () => ({ kind: 'crypto_price', source: 'Coin Metrics', observed_at: 1794100000, rows: [{ time: '2026-11-06', price: 70000 }, { time: '2026-11-07', price: 75000 }], prices: [{ time: '2026-11-06T00:00:00Z', value: 70000 }, { time: '2026-11-07T00:00:00Z', value: 75000 }] });
  const cards = createResearchCards({ home, now: () => NOW, runTool: async (name, args) => { const tool = (await import('../research-mcp.mjs')).researchTools({}, {}).find(x => x.name === name); return name === 'get_macro_board' ? { kind: 'macro_board', source: 'Macro', observed_at: 1794100000, quotes: [{ label: '<b>SPX</b>', status: 'available', price: 5000, change_pct: 1 }] } : runTool(name, args, tool); } });
  t.after(() => cards.close());
  const tools = Object.fromEntries(cards.tools({ threadId: 't1' }).map(x => [x.name, x.handler]));
  const made = await tools.create_card({ title: 'Macro <now>', source: 'macro_board', dashboard: 'Morning' });
  if (made.error) assert.fail(made.error);
  const id = made.card.id;
  const moved = await tools.move_card({ card_id: id, dashboard: 'Weekly', position: 3 });
  assert.deepEqual([moved.card.dashboard, moved.card.position, moved.card.version], ['Weekly', 3, 2]);
  const dashboards = tools.list_dashboards();
  assert.deepEqual(dashboards.dashboards.map(d => [d.name, d.items.length]), [['Weekly', 1]]);
  const published = await tools.publish_dashboard({ dashboard: 'Weekly' });
  if (published.error) assert.fail(published.error);
  const html = readFileSync(published.path, 'utf8');
  assert.ok(published.path.startsWith(join(home, 'published')));
  assert.equal(statSync(published.path).mode & 0o777, 0o600);
  assert.ok(!/<script|https?:\/\//i.test(html), 'no scripts or remote assets');
  assert.match(html, /Macro &lt;now&gt;/, 'titles are escaped');
  assert.ok(!html.includes('<b>SPX</b>'), 'source text is escaped');
  const removed = await tools.remove_card({ card_id: id });
  assert.equal(removed.card.status, 'removed');
  assert.equal(tools.list_dashboards().dashboards.length, 0);
  assert.match((await tools.publish_dashboard({ dashboard: 'Weekly' })).error, /No cards on the dashboard Weekly; nothing published/);
});

test('the macro board quotes ETH and SOL next to BTC (2026-11-11: "and eth?" found no ETH on the board)', async () => {
  const { createMacroBoard } = await import('../../research/sources/macro-board/macro-board.mjs');
  const ctx = (name, mid) => [{ name }, { midPx: String(mid), prevDayPx: String(mid) }];
  const fetchImpl = async (_url, init) => { const dex = JSON.parse(init.body).dex; const rows = dex ? [] : [ctx('BTC', 74000), ctx('ETH', 2066), ctx('SOL', 83)]; return { ok: true, json: async () => [{ universe: rows.map(r => r[0]) }, rows.map(r => r[1])] }; };
  const board = await createMacroBoard({ fetchImpl })();
  assert.deepEqual(['Bitcoin', 'Ether', 'Solana'].map(l => board.quotes.find(q => q.label === l)?.price), [74000, 2066, 83]);
});
