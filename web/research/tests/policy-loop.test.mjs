// The improvement loop: versioned policy with rollback, the runtime overlay, turn traces, mining and the promotion
// gate, the critic held outside the loop, cadence by reward, and the judge's labeled decisions.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, mkdirSync, copyFileSync, appendFileSync, readFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { DatabaseSync } from 'node:sqlite';
import { createPolicyStore, baseline, cadenceOf } from '../learning/policy-store.mjs';
import { createPolicyLoop, classifyTurn, mine, MIN_FORWARD_GRADED } from '../learning/policy-loop.mjs';
import { createTurnTraces } from '../learning/turn-traces.mjs';
import { createCritic, CRITIC_FILES } from '../learning/critic.mjs';
import { createJudgeLog, MIN_LABELS } from '../learning/judge-data.mjs';
import { createRecallJudge } from '../core/recall-judge.mjs';
import { mapText, mapBudget, GROUPS, CORE_TOOLS } from '../core/tool-map.mjs';
import { selectPlaybook, PLAYBOOKS } from '../core/playbooks.mjs';
import { runAgentTurn } from '../core/local-research-agent.mjs';

const PKG = fileURLToPath(new URL('../', import.meta.url));
const T0 = 1_794_000_000;
const temp = t => { const d = mkdtempSync(join(tmpdir(), 'loop-')); t.after(() => rmSync(d, { recursive: true, force: true })); return d; };
const NAMES = [...GROUPS.flatMap(g => g.tools), ...CORE_TOOLS];

test('versions: only editable fields, cadence by field, promotion retires the incumbent, rollback adds a version and erases nothing', t => {
  let clock = T0 * 1000;
  const store = createPolicyStore({ home: temp(t), now: () => clock });
  t.after(() => store.close());
  assert.equal(store.incumbent('map:flow').version, 0, 'version 0 is the code');
  assert.throws(() => store.propose({ artifact: 'map:flow', changes: { tools: ['x'] } }), /cannot change tools/);
  assert.throws(() => store.propose({ artifact: 'playbook:recall', changes: { patterns: ['.*'] } }), /cannot change patterns/, 'regexes are not the loop\'s to write');
  assert.throws(() => store.propose({ artifact: 'map:flow', changes: { not: baseline('map:flow').not } }), /same as the incumbent/);
  // One character over the live budget, spread over fields that each stay under their own 320-character cap.
  let over = mapBudget() - mapText([...GROUPS.flatMap(g => g.tools), ...CORE_TOOLS]).length + 1;
  const overflow = Object.fromEntries(['ask', 'not', 'gate', 'returns'].map(k => { const text = baseline('map:flow')[k], add = Math.min(over, 320 - text.length); over -= add; return [k, text + 'x'.repeat(add)]; }));
  assert.equal(over, 0, 'the fields have room to carry the overflow');
  assert.throws(() => store.propose({ artifact: 'map:flow', changes: overflow }), /over its \d+ budget/, 'the map budget holds for candidates too');
  assert.throws(() => store.propose({ artifact: 'map:nope', changes: { ask: 'abc' } }), /unknown artifact/);
  assert.throws(() => store.propose({ artifact: 'playbook:recall', changes: { groups: ['not_a_group'] } }), /tool-map groups/);
  const v1 = store.propose({ artifact: 'map:flow', changes: { not: 'fills, feeds or a tape (perps)' }, rationale: 'r' });
  assert.deepEqual([v1.version, v1.status, v1.cadence, v1.parent_version], [1, 'candidate', 'eval', 0]);
  assert.equal(cadenceOf('playbook:recall', { ...baseline('playbook:recall'), steps: ['A different first step for recall.'] }, baseline('playbook:recall')), 'market', 'advice is market cadence');
  assert.equal(cadenceOf('playbook:recall', { ...baseline('playbook:recall'), groups: ['desk'] }, baseline('playbook:recall')), 'eval');
  assert.deepEqual(store.active().versions, {}, 'a candidate is not in force');
  clock += 1000;
  store.decide(v1.id, { promote: true, gate: { decision: 'promoted' }, critic_sha: 'c' });
  assert.deepEqual(store.active().versions, { 'map:flow': 1 });
  assert.match(store.active().groups.flow.not, /fills, feeds or a tape/);
  const v2 = store.propose({ artifact: 'map:flow', changes: { gate: 'only when asked' } });
  const stale = store.propose({ artifact: 'map:flow', changes: { returns: 'state, crossings' } });
  store.decide(v2.id, { promote: true, gate: {}, critic_sha: 'c' });
  assert.throws(() => store.decide(stale.id, { promote: true, gate: {}, critic_sha: 'c' }), /incumbent changed/, 'a candidate is judged against the incumbent it was proposed on');
  assert.throws(() => store.decide(v2.id, { promote: false }), /not a candidate/);
  const back = store.rollback({ artifact: 'map:flow', version: 1 });
  assert.deepEqual([back.version, back.origin, back.status], [4, 'owner', 'incumbent']);
  assert.deepEqual(store.active().groups.flow, store.get(v1.id).body);
  store.rollback({ artifact: 'map:flow', version: 0 });
  assert.deepEqual(store.active().groups.flow, baseline('map:flow'), 'rollback to 0 puts the code\'s text back');
  assert.throws(() => store.rollback({ artifact: 'map:flow', version: 3 }), /never in force/, 'a stale candidate never in force cannot be rolled back to');
  assert.equal(store.history({ artifact: 'map:flow' }).length, 5, 'every version kept');
});

test('the overlay reaches the turn: the map text, the playbook (never its patterns), and a policy event with the versions', async () => {
  const groups = { flow: { ...baseline('map:flow'), not: 'MARKER-NOT-TEXT' } };
  assert.match(mapText(NAMES, groups), /flow \(\d+\) — Order flow\. Ask for: .*Not for: MARKER-NOT-TEXT\./);
  assert.doesNotMatch(mapText(NAMES), /MARKER-NOT-TEXT/);
  const recall = PLAYBOOKS.find(p => p.id === 'recall'), q = 'What did we decide last week about SOL?';
  assert.equal(selectPlaybook(q).id, 'recall');
  const over = selectPlaybook(q, { recall: { steps: ['MARKER step one, longer than ten characters.'] } });
  assert.deepEqual(over.steps, ['MARKER step one, longer than ten characters.']);
  assert.equal(over.patterns, recall.patterns);
  const seen = [], events = [];
  await runAgentTurn({ question: q, tools: NAMES.map(name => ({ name, description: `${name}.`, inputSchema: { type: 'object', properties: {}, additionalProperties: true }, handler: () => ({}) })), emit: e => events.push(e),
    policy: { groups, playbooks: { recall: { steps: ['MARKER step one, longer than ten characters.'] } }, versions: { 'map:flow': 3 } },
    modelCall: async ({ messages }) => { seen.push(...messages.filter(m => m.role === 'system').map(m => String(m.content))); return { content: 'Done.', tool_calls: [] }; } });
  assert.ok(seen.some(m => m.includes('MARKER-NOT-TEXT')), 'the promoted map text is what the model reads');
  assert.ok(seen.some(m => m.includes('MARKER step one')), 'the promoted playbook steps are what the model reads');
  assert.deepEqual(events.find(e => e.type === 'policy')?.versions, { 'map:flow': 3 });
});

test('traces: a turn recorded from its events, its outcome, refs to forward-gradable results; older conversations read too', t => {
  const home = temp(t), traces = createTurnTraces({ home, now: () => T0 * 1000 });
  t.after(() => traces.close());
  const a = traces.begin({ threadId: 'th', question: 'Is BTC funding high?', provider: 'codex', policy: { 'map:perps': 2 } });
  for (const e of [{ type: 'playbook', id: 'markets' }, { type: 'route', groups: ['perps'] }, { type: 'tool_progress', tool: 'get_funding', status: 'running' }, { type: 'tool_progress', tool: 'get_funding', status: 'failed' },
    { type: 'tool_progress', tool: 'freeze_hypothesis', status: 'running' }, { type: 'evidence', name: 'freeze_hypothesis', data: { kind: 'hypothesis', id: 'h1' } }]) a.observe(e);
  assert.equal(a.end({ answer: 'I could not verify the model’s numerical summary. Check the tool results above.' }), 'unverified');
  const dir = join(home, 'research-chats'), id = '11111111-2222-4333-8444-555555555555';
  mkdirSync(dir);
  const db = new DatabaseSync(join(dir, `${id}.sqlite`));
  db.exec('CREATE TABLE messages (i INTEGER, kind TEXT, text TEXT)');
  for (const [i, kind, text] of [[1, 'user', 'What did we find last time about ETH?'], [2, 'tool', JSON.stringify({ name: 'recall_runs', args: {}, payload: { runs: [] } })], [3, 'talk', 'We found nothing.']]) db.prepare('INSERT INTO messages VALUES (?, ?, ?)').run(i, kind, text);
  db.close();
  const all = traces.list();
  assert.equal(all.length, 2);
  const traced = all.find(x => x.source === 'trace');
  assert.deepEqual([traced.playbook, traced.groups, traced.outcome, traced.policy], ['markets', ['perps'], 'unverified', { 'map:perps': 2 }]);
  assert.deepEqual(traced.tools, [{ name: 'get_funding', error: true }, { name: 'freeze_hypothesis', error: false }]);
  assert.deepEqual(traced.refs, [{ hypothesis: 'h1' }]);
  const old = all.find(x => x.source === 'conversation');
  assert.deepEqual([old.playbook, old.playbook_inferred, old.groups, old.tools.map(x => x.name), old.outcome], ['recall', true, [], ['recall_runs'], 'answered'], 'no route was recorded then');
});

test('a full trace page skips saved chats, but a short page fills from distinct older turns', t => {
  const home = temp(t), id = '11111111-2222-4333-8444-555555555555', dir = join(home, 'research-chats');
  let reads = 0;
  const traces = createTurnTraces({ home, evidence: { get() { reads++; return { payload: { runs: [] } }; } } });
  t.after(() => traces.close());
  traces.begin({ threadId: id, question: 'Already traced' }).end({ answer: 'Yes.' });
  mkdirSync(dir);
  const db = new DatabaseSync(join(dir, `${id}.sqlite`));
  db.exec('CREATE TABLE messages (i INTEGER PRIMARY KEY, kind TEXT, text TEXT)');
  const insert = db.prepare('INSERT INTO messages (kind, text) VALUES (?, ?)');
  insert.run('user', 'Already traced');
  insert.run('user', 'Older turn');
  insert.run('tool', JSON.stringify({ name: 'recall_runs', args: {}, evidence_id: 'ev_0123456789abcdef' }));
  db.close();
  assert.deepEqual(traces.list({ limit: 0 }), []);
  assert.deepEqual(traces.list({ limit: 1 }).map(t => t.question), ['Already traced']);
  assert.equal(reads, 0);
  const page = traces.list({ limit: 2 });
  assert.deepEqual(page.map(t => t.question), ['Already traced', 'Older turn']);
  assert.equal(page[1].tools[0].name, 'recall_runs');
  assert.equal(reads, 1);
});

test('mining sorts turns into passes and failures per artifact; a turn that read no data counts for nothing', () => {
  const turn = (q, tools, outcome = 'answered', extra = {}) => ({ id: q, question: q, tools: tools.map(n => (typeof n === 'string' ? { name: n, error: false } : n)), outcome, groups: [], playbook: null, policy: {}, ...extra });
  assert.deepEqual(classifyTurn(turn('a', ['get_funding'])), { pass: true, failure: null });
  assert.deepEqual(classifyTurn(turn('b', [{ name: 'get_funding', error: true }])), { pass: false, failure: 'tool_error' });
  assert.deepEqual(classifyTurn(turn('c', ['get_funding'], 'unverified')), { pass: false, failure: 'unverified' });
  assert.deepEqual(classifyTurn(turn('d', ['visualize_data'])), { pass: null, failure: null }, 'a visual only is not data');
  assert.deepEqual(classifyTurn(turn('d2', ['visualize_data'], 'unverified')), { pass: null, failure: null }, 'nor is an unverifiable chart of numbers the person typed');
  const packets = mine([turn('a', ['get_funding']), turn('b', [{ name: 'get_funding', error: true }]), turn('c', ['get_funding'], 'unverified', { playbook: 'markets' }), turn('d', [])]);
  const perps = packets.find(p => p.artifact === 'map:perps');
  assert.deepEqual([perps.passes.length, perps.failures.length, perps.by_failure], [1, 2, { tool_error: 1, unverified: 1 }]);
  assert.deepEqual(packets.find(p => p.artifact === 'playbook:markets').failures.map(f => f.id), ['c']);
  const visualOnly = mine([turn('e', ['get_funding', 'visualize_data'], 'unverified')]);
  assert.deepEqual(visualOnly.map(p => p.artifact), ['map:perps'], 'a visual does not put the presentation group on trial');
});

function fixtureCritic(t, home) {
  const root = temp(t);
  for (const f of CRITIC_FILES) { mkdirSync(dirname(join(root, f)), { recursive: true }); copyFileSync(join(PKG, f), join(root, f)); }
  return { critic: createCritic({ home, root, now: () => T0 * 1000 }), root };
}

test('the gate: no run without the owner-acknowledged critic; promote only on a golden gain without losing replay; reject otherwise', async t => {
  const home = temp(t), store = createPolicyStore({ home, now: () => T0 * 1000 }), traces = createTurnTraces({ home, now: () => T0 * 1000 });
  t.after(() => { store.close(); traces.close(); });
  const { critic, root } = fixtureCritic(t, home);
  for (let i = 0; i < 4; i++) { const tr = traces.begin({ question: `funding question ${i}` }); tr.observe({ type: 'tool_progress', tool: 'get_funding', status: 'running' }); tr.end({ answer: 'ok' }); }
  // Routing stub: under the candidate's text the "liquidations" case reaches its tool; replay turns reach perps either way unless the candidate says BREAK.
  const routeCase = async (question, overlay) => {
    const not = overlay.groups.perps?.not ?? '';
    if (question.startsWith('funding question')) return { tool: not.includes('BREAK') ? 'flow_state' : 'get_funding' };
    if (question === 'liquidations?') return { tool: not.includes('FIX') ? 'get_liquidations' : 'get_trades' };
    return { tool: 'get_funding' };
  };
  const golden = [{ id: 'liq', question: 'liquidations?', tools: ['get_liquidations'] }, { id: 'fund-case', question: 'funding?', tools: ['get_funding'] }];
  const loop = createPolicyLoop({ store, critic, traces, routeCase, goldenCases: golden, now: () => T0 * 1000, modelCall: async () => null });
  const c1 = store.propose({ artifact: 'map:perps', changes: { not: 'candles (markets) FIX' } });
  assert.equal((await loop.gate({ id: c1.id })).decision, 'not_run', 'no acknowledgment, no gate');
  assert.equal(store.get(c1.id).status, 'candidate');
  critic.acknowledge();
  const broken = store.propose({ artifact: 'map:perps', changes: { not: 'candles (markets) FIX BREAK' } });
  const rb = await loop.gate({ id: broken.id });
  assert.deepEqual([rb.decision, rb.golden.candidate_correct, rb.golden.incumbent_correct], ['rejected', 2, 1], 'a golden gain is not enough');
  assert.match(rb.reason, /replay fell from 4 to 0 of 4/, 'it lost the past turns that worked');
  const r = await loop.gate({ id: c1.id });
  assert.deepEqual([r.decision, r.golden.incumbent_correct, r.golden.candidate_correct, r.golden.wins, r.replay.cases], ['promoted', 1, 2, ['liq'], 4]);
  assert.equal(store.active().versions['map:perps'], 1);
  assert.equal(store.get(c1.id).critic_sha, critic.check().sha256, 'the verdict records the critic it was judged under');
  const c2 = store.propose({ artifact: 'map:perps', changes: { not: 'candles (markets) FIX BREAK' } });
  const r2 = await loop.gate({ id: c2.id });
  assert.equal(r2.decision, 'rejected');
  assert.match(r2.reason, /needs a gain of 1/);
  const c3 = store.propose({ artifact: 'map:perps', changes: { gate: 'one venue per call, please' } });
  assert.equal((await loop.gate({ id: c3.id })).decision, 'rejected', 'no gain on the golden suite: the incumbent stays');
  let outage = true;
  const flaky = createPolicyLoop({ store, critic, traces, goldenCases: golden, now: () => T0 * 1000, modelCall: async () => null, routeCase: async (q, o) => (outage && q === 'funding?' ? { tool: null, error: 'Codex turn did not complete: usage limit' } : routeCase(q, o)) });
  const c5 = store.propose({ artifact: 'map:perps', changes: { not: 'candles (markets) FIX, and depth (markets)' } });
  const r5 = await flaky.gate({ id: c5.id });
  assert.equal(r5.decision, 'not_run', 'a provider outage voids the comparison');
  assert.match(r5.reason, /1 golden routes failed \(Codex turn did not complete: usage limit\); the comparison is void/);
  assert.equal(store.get(c5.id).status, 'candidate');
  outage = false;
  appendFileSync(join(root, 'eval/routing-eval.mjs'), '\n// edited\n');
  const c4 = store.propose({ artifact: 'map:perps', changes: { returns: 'trades and funding only' } });
  const r4 = await loop.gate({ id: c4.id });
  assert.equal(r4.decision, 'not_run');
  assert.match(r4.reason, /critic changed since the owner acknowledged it \(eval\/routing-eval\.mjs\)/);
});

test('advice moves at the market\'s cadence: no gate before 20 forward grades, nor within 14 days of the last change', async t => {
  let clock = T0 * 1000;
  const home = temp(t), store = createPolicyStore({ home, now: () => clock }), traces = createTurnTraces({ home, now: () => clock });
  t.after(() => { store.close(); traces.close(); });
  const { critic } = fixtureCritic(t, home);
  critic.acknowledge();
  let graded = 5;
  const tr = traces.begin({ question: 'Freeze a hypothesis on BTC' }); tr.observe({ type: 'playbook', id: 'recall' }); tr.observe({ type: 'tool_progress', tool: 'freeze_hypothesis', status: 'running' }); tr.observe({ type: 'evidence', name: 'flow_screen', data: { crossings: [{ trigger: 'flow-v1:x:5m' }] } }); tr.end({ answer: 'ok' });
  const loop = createPolicyLoop({ store, critic, traces, routeCase: async () => ({ tool: 'recall_runs' }), goldenCases: [{ id: 'r1', question: 'q', tools: ['recall_runs'] }], now: () => clock, modelCall: async () => null,
    forward: { triggerRecord: () => ({ graded, hit: Math.floor(graded / 2) }) } });
  const c = store.propose({ artifact: 'playbook:recall', changes: { answer: ['Lead with what was decided and when, then what changed since.'] } });
  assert.equal(c.cadence, 'market');
  const early = await loop.gate({ id: c.id });
  assert.equal(early.decision, 'not_run');
  assert.match(early.reason, new RegExp(`5 forward-graded outcomes; ${MIN_FORWARD_GRADED} are needed`));
  graded = 24;
  const ok = await loop.gate({ id: c.id });
  assert.equal(ok.decision, 'promoted', 'with the forward record, advice needs no golden loss');
  clock += 3 * 86400_000;
  const c2 = store.propose({ artifact: 'playbook:recall', changes: { answer: ['Say what was decided, when, and what new data says now.'] } });
  const soon = await loop.gate({ id: c2.id });
  assert.match(soon.reason, /3\.0 days ago; advice changes at most every 14 days/);
  const review = await loop.review({ artifact: 'playbook:recall' });
  assert.equal(review.verdict, 'too_early', 'the new version has no forward record of its own yet');
});

test('a proposal changes only the fields the cadence allows; too few failures is nothing to learn from', async t => {
  const home = temp(t), store = createPolicyStore({ home, now: () => T0 * 1000 });
  t.after(() => store.close());
  const asked = [], replies = ['{"operator":"update","changes":{"groups":["desk"],"steps":["Try a new first step here."]},"rationale":"failing recall turns loaded nothing"}', '{"operator":"add_condition","changes":{"groups":["desk"]},"rationale":"failing recall turns loaded nothing"}'];
  const loop = createPolicyLoop({ store, critic: { check: () => ({ ok: true, sha256: 's' }) }, traces: { list: () => [] }, routeCase: async () => ({}), goldenCases: [], modelCall: async input => { asked.push(input); return { content: replies[Math.min(asked.length - 1, 1)] }; } });
  const packet = { artifact: 'playbook:recall', passes: [{ id: 'p', question: 'q', tools: ['recall_runs'] }], failures: ['a', 'b', 'c'].map(id => ({ id, question: id, tools: [], failure: 'unverified' })), by_failure: { unverified: 3 } };
  const r = await loop.propose({ artifact: 'playbook:recall', packet });
  assert.deepEqual(r.candidate.body.groups, ['desk']);
  assert.deepEqual(r.candidate.body.steps, baseline('playbook:recall').steps, 'advisory steps cannot change without forward grades');
  assert.match(asked[1].messages.at(-1).content, /failed validation: only these fields may change: groups, guard \(not steps\)/, 'the invalid extraction was sent back with its error, not trimmed silently');
  assert.equal(r.candidate.cadence, 'eval');
  assert.match(asked[0].messages[0].content, /only these fields: groups, guard\./);
  assert.match(asked[0].messages[1].content, /FAILED: "a"/);
  assert.match((await loop.propose({ artifact: 'map:desk', packet: { ...packet, failures: packet.failures.slice(0, 2) } })).skipped, /at least 3 are needed/);
});

test('the critic stays outside: the loop and store write no files, no desk tool labels or acknowledges, and labels come only from the owner\'s terminal', async t => {
  for (const f of ['learning/policy-loop.mjs', 'learning/policy-store.mjs']) assert.doesNotMatch(readFileSync(join(PKG, f), 'utf8'), /writeFile|appendFile|createWriteStream|\.acknowledge\(|\.label\(|critic-ack/, `${f} touches the critic`);
  const { createDeskExtensions } = await import('../core/desk-extensions.mjs'), { createLearning } = await import('../learning/index.mjs');
  const home = temp(t), desk = createDeskExtensions({ home }), learning = createLearning({ home, tools: () => desk.tools(), research: desk.research, reputation: desk.reputation, jobs: desk.jobs, operatorTools: true, loopModelCall: async () => ({ content: '' }) });
  t.after(() => { learning.close(); desk.close(); });
  const names = [...desk.tools(), ...learning.tools()].map(x => x.name);
  for (const n of ['improve_policy', 'policy_versions', 'rollback_policy', 'policy_review', 'judge_decisions']) assert.ok(names.includes(n), n);
  assert.deepEqual(names.filter(n => /^(label|ack)|_label$|acknowledge|critic|golden/.test(n)), [], 'no tool reaches the critic');
  const started = await learning.tools().find(x => x.name === 'improve_policy').handler({});
  assert.equal(started.not_started, true, 'without the owner\'s acknowledgment the loop does not start');
  assert.match(started.reason, /critic\.mjs ack/);
});

test('judge decisions: every verdict logged, the owner\'s labels as truth, chat-format export, and a candidate judge gated on agreement', async t => {
  const home = temp(t), log = createJudgeLog({ home, now: () => T0 * 1000 }), store = createPolicyStore({ home, now: () => T0 * 1000 });
  t.after(() => { log.close(); store.close(); });
  const judge = createRecallJudge(async () => ({ content: '{"admit":[1],"why":"same asset"}' }), { log: d => log.record(d), judge: 'codex' });
  const cands = [{ question: 'ETH funding', tool: 'get_funding', args: {} }, { question: 'BTC funding', tool: 'get_funding', args: {} }];
  const v = await judge('BTC funding now?', cands);
  assert.deepEqual(v.admitted.map(c => c.question), ['BTC funding']);
  const [d] = log.list({});
  assert.deepEqual([d.admitted, d.judge, d.label], [[1], 'codex', null]);
  assert.throws(() => log.label({ id: d.id, verdict: 'wrong' }), /indices that should have been admitted/);
  assert.throws(() => log.label({ id: d.id, verdict: 'wrong', admit: [1] }), /label it correct/);
  log.label({ id: d.id, verdict: 'wrong', admit: [0, 1] });
  const [ex] = log.examples();
  assert.equal(ex.messages.at(-1).content, '{"admit":[0,1],"why":"owner-labeled"}');
  assert.equal(ex.messages[0].role, 'system');
  const c = store.propose({ artifact: 'judge:recall', changes: { provider: 'ollama', model: 'qwen3:4b' }, origin: 'owner' });
  assert.match((await log.gateJudge({ store, id: c.id, callFor: () => async () => ({ content: '{"admit":[0,1]}' }) })).reason, new RegExp(`${MIN_LABELS} before a judge can be compared`));
  for (let i = 1; i < MIN_LABELS; i++) { const id = log.record({ question: `q${i}`, candidates: cands, admitted: [1] }); log.label({ id, verdict: 'wrong', admit: [0, 1] }); }
  const verdicts = { turn: '{"admit":[1]}', ollama: '{"admit":[0,1]}' };
  const r = await log.gateJudge({ store, id: c.id, callFor: body => async () => ({ content: verdicts[body.provider] }) });
  assert.deepEqual([r.decision, r.incumbent.rate, r.candidate.rate], ['promoted', 0, 1]);
  assert.deepEqual(store.active().judge.recall, { provider: 'ollama', model: 'qwen3:4b' });
  const worse = store.propose({ artifact: 'judge:recall', changes: { model: 'tiny:1b' }, origin: 'owner' });
  const rw = await log.gateJudge({ store, id: worse.id, callFor: body => async () => ({ content: body.model === 'tiny:1b' ? '{"admit":[]}' : '{"admit":[0,1]}' }) });
  assert.deepEqual([rw.decision, rw.candidate.rate, rw.incumbent.rate], ['rejected', 0, 1], 'a judge that agrees less with the owner is not promoted');
});

test('a turn that failed only because a source was down is external: it teaches nothing and is counted apart', () => {
  const t = (id, error_text) => ({ id, question: id, tools: [{ name: 'get_funding', error: true, error_text }], outcome: 'answered', groups: [], playbook: null, policy: {} });
  assert.deepEqual(classifyTurn(t('a', 'Binance returned HTTP 503')), { pass: null, failure: null, attribution: 'external' });
  assert.deepEqual(classifyTurn(t('b', 'Codex turn did not complete: usage limit')), { pass: null, failure: null, attribution: 'external' });
  assert.deepEqual(classifyTurn(t('c', 'symbol must look like BTC or BTCUSDT')), { pass: false, failure: 'tool_error' }, 'a bad argument is the policy\'s fault');
  const [p] = mine([t('a', 'HTTP 502'), t('b', 'ETIMEDOUT'), t('c', 'bad symbol')]);
  assert.deepEqual([p.artifact, p.failures.length, p.external], ['map:perps', 1, 2]);
});

test('minimal revision: none and reinforce change nothing; an added condition must keep the old content; a rewrite needs a bigger gain', async t => {
  const home = temp(t), store = createPolicyStore({ home, now: () => T0 * 1000 });
  t.after(() => store.close());
  const packet = { artifact: 'playbook:data_check', passes: [], failures: ['a', 'b', 'c'].map(id => ({ id, question: id, tools: [], failure: 'unverified' })), by_failure: { unverified: 3 } };
  let reply;
  const groupsOf = o => o.playbooks.data_check?.groups ?? ['catalog'];
  const loop = createPolicyLoop({ store, critic: { check: () => ({ ok: true, sha256: 's' }) }, traces: { list: () => [] }, goldenCases: [{ id: 'g1', question: 'g1', tools: ['get_series'] }, { id: 'g2', question: 'g2', tools: ['check_data'] }],
    routeCase: async (q, o) => ({ tool: q === 'g1' ? (groupsOf(o).includes('series') ? 'get_series' : 'list_data_catalog') : (groupsOf(o).includes('catalog') ? 'check_data' : 'get_series') }), modelCall: async () => ({ content: JSON.stringify(reply) }) });
  reply = { operator: 'reinforce', rationale: 'the passing turns rely on it' };
  assert.match((await loop.propose({ artifact: 'playbook:data_check', packet })).skipped, /^reinforce: the passing turns rely on it/);
  reply = { operator: 'none', rationale: 'not this playbook' };
  assert.match((await loop.propose({ artifact: 'playbook:data_check', packet })).skipped, /^none:/);
  reply = { operator: 'add_condition', changes: { groups: ['catalog', 'series'] }, rationale: 'r' };
  const narrow = (await loop.propose({ artifact: 'playbook:data_check', packet })).candidate;
  assert.equal(narrow.operator, 'add_condition');
  reply = { operator: 'add_condition', changes: { groups: ['series'] }, rationale: 'r' };
  const claimed = (await loop.propose({ artifact: 'playbook:data_check', packet })).candidate;
  assert.equal(claimed.operator, 'update', 'a "condition" that drops what was there is a rewrite');
  assert.equal(claimed.evidence.claimed, 'add_condition');
  const r1 = await loop.gate({ id: claimed.id });
  assert.equal(r1.decision, 'rejected');
  assert.match(r1.reason, /golden 1 vs 1 of 2: a rewrite needs a gain of 2/);
  assert.equal((await loop.gate({ id: narrow.id })).decision, 'promoted', 'the narrowing gains one case, which is enough for it');
});
