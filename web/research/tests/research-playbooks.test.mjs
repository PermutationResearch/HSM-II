// Playbooks are chosen per question and reach the model as one extra system message after the unchanged main prompt.
import test from 'node:test';
import assert from 'node:assert/strict';
import { PLAYBOOKS, playbookMessage, selectPlaybook } from '../core/playbooks.mjs';
import { runAgentTurn } from '../core/local-research-agent.mjs';
import { GOLDEN_QUESTIONS, gradeGolden } from '../eval/golden-questions.mjs';

const pick = q => selectPlaybook(q)?.id ?? null;

test('each common question type selects its playbook, and an unrelated question selects none', () => {
  assert.equal(pick('Is there enough NVDA stock-token data to research the pool vs quote gap?'), 'data_check');
  assert.equal(pick('What did we find earlier about NVDA pool gap data?'), 'recall');
  assert.equal(pick('Which saved research rules and watches do I have, and how have they done since they were frozen?'), 'saved_rules');
  assert.equal(pick('How does BTC compare between Backpack and Hyperliquid perpetuals right now?'), 'venue_compare');
  assert.equal(pick("What is today's daily crypto forecast?"), 'forecast');
  assert.equal(pick('What is Polymarket pricing for a Fed rate cut in December?'), 'polymarket_odds');
  assert.equal(pick('Draft a hypothetical scenario for the next Fed meeting'), 'scenario');
  assert.equal(pick('Compare BTC and ETH prices over the last 90 days'), 'crypto_compare');
  assert.equal(pick('What data can you get from Thelma?'), 'thelma');
  assert.equal(pick('What does Kalshi price for the December Fed decision?'), 'polymarket_odds', 'Kalshi questions use the odds playbook');
  assert.equal(pick('Explain what a perpetual future is'), null);
  assert.equal(new Set(PLAYBOOKS.map(p => p.id)).size, PLAYBOOKS.length, 'ids are unique');
});

test('the thin-data playbook forbids running a study on thin data and asks for the numbers', () => {
  const text = playbookMessage(PLAYBOOKS.find(p => p.id === 'data_check'));
  assert.match(text, /do not call optimize_research, score_custom_research_rule, run_research_sensitivity/);
  assert.match(text, /policy minimum/);
});

test('the matched playbook is a separate system message after the main prompt; the main prompt does not change', async () => {
  const seen = [];
  const run = question => runAgentTurn({ question, tools: [], emit: () => {}, modelCall: async ({ messages }) => { seen.push(messages); return { content: 'Done.' }; } });
  await run('Is there enough NVDA data to test this?');
  await run('Explain what a perpetual future is');
  const [withBook, without] = seen;
  assert.equal(withBook[0].content, without[0].content, 'main system prompt bytes are identical, so its cache holds');
  assert.ok(withBook.some(m => m.role === 'system' && m.content.startsWith('Playbook for this question: Is there enough data')));
  assert.ok(!without.some(m => m.role === 'system' && m.content.startsWith('Playbook for this question')));
});

test('golden grading: the thin-data case passes on a check-only run with numbers and fails when a study runs', () => {
  const golden = GOLDEN_QUESTIONS.find(g => g.id === 'thin_data');
  const run = (tools, answer) => [{ type: 'playbook', id: 'data_check' }, ...tools.map((tool, i) => ({ type: 'tool_progress', id: String(i), status: 'running', tool })), { type: 'answer', text: answer }];
  const good = gradeGolden(golden, run(['list_data_catalog', 'check_data'], 'Not enough: 12 complete rows against a policy minimum of 30.'));
  assert.equal(good.pass, true, good.failures.join('; '));
  const bad = gradeGolden(golden, run(['check_data', 'optimize_research'], 'Not enough: 12 rows against 30.'));
  assert.deepEqual(bad.failures, ['called optimize_research, which this question must not run']);
  const vague = gradeGolden(golden, run(['check_data'], 'The data looks limited.'));
  assert.equal(vague.pass, false, 'an answer without its numbers fails');
});

test('golden grading: the recall case accepts a cited saved title or a plain "none matches", and nothing else', () => {
  const golden = GOLDEN_QUESTIONS.find(g => g.id === 'cross_thread_recall');
  const run = answer => [{ type: 'playbook', id: 'recall' }, { type: 'tool_progress', id: '1', status: 'running', tool: 'research_memory_threads' },
    { type: 'evidence', name: 'research_memory_threads', data: { threads: [{ id: 'a', title: 'Is there enough NVDA stock-token data' }] } }, { type: 'answer', text: answer }];
  assert.equal(gradeGolden(golden, run('In "Is there enough NVDA stock-token data", we found 12 rows, short of 30.')).pass, true);
  assert.equal(gradeGolden(golden, run('No saved conversation matches NVDA pool gap data.')).pass, true);
  assert.equal(gradeGolden(golden, run('NVDA pool gaps are usually small.')).pass, false, 'a general-knowledge answer fails');
});

test('golden grading: routing cases check how the tools came into view', () => {
  const known = GOLDEN_QUESTIONS.find(g => g.id === 'known_playbook_path'), novel = GOLDEN_QUESTIONS.find(g => g.id === 'novel_path');
  const run = (routes, tool, answer) => [{ type: 'playbook', id: 'saved_rules' }, ...routes.map(([path, groups]) => ({ type: 'route', path, groups, why: '' })), { type: 'tool_progress', id: '1', status: 'running', tool }, { type: 'answer', text: answer }];
  assert.equal(gradeGolden(known, run([['playbook', ['workspace', 'polymarket_studies']]], 'research_market_pulse', 'You have one saved rule.')).pass, true);
  assert.match(gradeGolden(known, run([['playbook', ['workspace', 'polymarket_studies']], ['map', ['catalog']]], 'research_market_pulse', 'One rule.')).failures.join(' '), /still walked the map/);
  const novelRun = routes => [...routes.map(([path, groups]) => ({ type: 'route', path, groups, why: '' })), { type: 'tool_progress', id: '1', status: 'running', tool: 'get_free_chain_tvl' }, { type: 'answer', text: 'Solana TVL rose.' }];
  assert.equal(gradeGolden(novel, novelRun([['map', []], ['map', ['markets']]])).pass, true);
  assert.match(gradeGolden(novel, novelRun([['map', []], ['implicit', ['markets']]])).failures.join(' '), /group markets not loaded by map/, 'reaching the tool without loading its group is not the map path');
});

// Funding route (owner-approved 2026-11-09). A funding question that named Hyperliquid with "compare" or "vs" used to
// select venue_compare, which preloads price tools; the model then spent one whole call loading the funding tools
// (4.7 to 27 s in live turns). Funding questions now select the funding playbook, which preloads perps.
test('a funding question selects the funding playbook, whose preloaded group holds get_funding', () => {
  for (const q of ['What is BTC funding right now on Hyperliquid versus Binance and Bybit?', 'Compare BTC funding across Hyperliquid, Binance and Bybit right now.',
    'Is funding on Hyperliquid BTC perps positive right now, and how does it compare with other venues?', 'Compare BTC and ETH funding on Hyperliquid, then check Binance and Bybit for both',
    'Is BTC funding rich right now?', 'What is ETH funding on Backpack?']) assert.equal(pick(q), 'funding', q);
  assert.deepEqual(PLAYBOOKS.find(p => p.id === 'funding').groups, ['perps']);
  // Without this line the model called load_tools for the group already loaded, spending the call anyway (live, 9 of 10 runs).
  assert.match(playbookMessage(PLAYBOOKS.find(p => p.id === 'funding')), /calls get_funding directly, with no load_tools call/);
});

test('the funding route leaves price comparisons, asset comparisons and other funding meanings where they were', () => {
  assert.equal(pick('compare backpack vs hyperliquid btc'), 'venue_compare');
  assert.equal(pick('Is Hyperliquid cheaper than Backpack for BTC right now?'), 'venue_compare');
  assert.equal(pick('Compare BTC and ETH prices over the last 90 days'), 'crypto_compare');
  assert.equal(pick('What did we find about SOL funding in earlier conversations?'), 'recall', 'recall outscores it');
  for (const q of ['How much funding does a BTC perpetual long pay on Thalex?', 'Run the funding check for BTC every hour', 'Watch BTC funding and alert me above 20%',
    'Which trade.xyz stock perps moved the most today, and what is their funding?', 'What is the funding round for Anthropic?']) assert.notEqual(pick(q), 'funding', q);
});

test('in a real turn a funding question can read funding on its first model call, with no call spent loading tools', async () => {
  const funding = { name: 'get_funding', description: 'get_funding', inputSchema: { type: 'object', properties: {}, additionalProperties: true }, handler: async () => ({ kind: 'perp_funding', symbol: 'BTC', current: { rate_pct: 0.00125 } }) };
  const price = { name: 'compare_venue_prices', description: 'compare_venue_prices', inputSchema: { type: 'object', properties: {}, additionalProperties: true }, handler: async () => ({}) };
  const offered = [], events = [];
  const modelCall = async input => {
    const names = input.tools.map(t => t.function?.name ?? t.name);
    offered.push(names);
    if (offered.length === 1 && !names.includes('get_funding')) return { tool_calls: [{ id: 'l', function: { name: 'load_tools', arguments: { groups: ['perps'], why: 'funding' } } }] };
    return offered.some((n, i) => i < offered.length - 1 && n.includes('get_funding')) || !names.includes('get_funding') ? { content: 'Funding is positive.', tool_calls: [] } : { tool_calls: [{ id: 'f', function: { name: 'get_funding', arguments: { venue: 'hyperliquid', symbol: 'BTC' } } }] };
  };
  await runAgentTurn({ question: 'Compare BTC funding across Hyperliquid, Binance and Bybit right now.', tools: [funding, price], emit: e => events.push(e), modelCall });
  assert.ok(offered[0].includes('get_funding'), `the first call already offers get_funding: ${JSON.stringify(offered[0])}`);
  assert.equal(offered.length, 2, 'one call reads funding, one answers');
  assert.deepEqual(events.find(e => e.type === 'route'), { type: 'route', path: 'playbook', groups: ['perps'], why: 'playbook funding' });
});

// Preloaded groups get used (2026-11-09). The tool map says to call load_tools before the first lookup, and on 7 of
// 12 playbook cases (Claude, one run each) the model spent its first call reloading groups the playbook had already
// loaded. The playbook's own message now says they are loaded.
test('a playbook that preloads groups tells the model to call their tools directly; one with none says nothing of it', () => {
  const line = /Its tool groups are already loaded: call their tools directly; load_tools only for a group it lacks\./;
  for (const p of PLAYBOOKS.filter(p => p.groups.length)) assert.match(playbookMessage(p), line, p.id);
  assert.doesNotMatch(playbookMessage(PLAYBOOKS.find(p => p.id === 'recall')), /already loaded/, 'recall preloads nothing');
});
