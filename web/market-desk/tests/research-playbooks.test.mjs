// Playbooks are chosen per question and reach the model as one extra system message after the unchanged main prompt.
import test from 'node:test';
import assert from 'node:assert/strict';
import { PLAYBOOKS, playbookMessage, selectPlaybook } from '../research/playbooks.mjs';
import { runAgentTurn } from '../research/local-research-agent.mjs';
import { GOLDEN_QUESTIONS, gradeGolden } from '../research/golden-questions.mjs';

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
