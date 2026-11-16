// Async tasks (brief §15 steps 1–3): one registry of detached work with states, a running budget, abort, provenance and
// the turn's trigger, results as evidence handles, dedup, and the five task tools. Tested through createSourceCalls,
// createAsyncTasks and the tools a turn receives, with fake tools and an in-memory evidence store.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createSourceCalls } from '../latency/source-calls.mjs';
import { createAsyncTasks, LIMIT } from '../latency/async-tasks.mjs';
import { createNumericReferences } from '../core/grounded-numbers.mjs';
import { checkClaims } from '../core/claim-check.mjs';

const rpc = data => ({ jsonrpc: '2.0', id: 1, result: { content: [{ type: 'text', text: 'ok' }], structuredContent: data } });
const later = () => { let resolve; const promise = new Promise(r => { resolve = r; }); return { promise, resolve }; };
const home = t => { const dir = mkdtempSync(join(tmpdir(), 'async-tasks-')); t.after(() => rmSync(dir, { recursive: true, force: true })); return dir; };
function evidenceStore() {
  const rows = new Map();
  return { rows, put: ({ tool, args, payload, threadId }) => { const id = `ev_${String(rows.size + 1).padStart(16, '0')}`; rows.set(id, { tool, args, payload, thread_id: threadId }); return id; }, get: id => rows.get(id) };
}
const turn = (evidence = evidenceStore()) => ({ threadId: 'thread-1', trigger: { kind: 'user_message', at: 1, question: 'BTC funding?' }, evidence });
function registry(t, options = {}) { const tasks = createAsyncTasks({ home: home(t), ...options }); t.after(() => tasks.close()); return tasks; }
/** A turn's task tools over fake read tools whose calls the test resolves by hand. */
function taskTools(tasks, ctx, reads = ['get_funding', 'get_book']) {
  const pending = [], calls = [];
  const turnTools = [...reads.map(name => ({ name, annotations: { readOnlyHint: true }, handler: (args, { signal }) => { calls.push({ name, args, signal }); const d = later(); pending.push(d); return d.promise; } })), { name: 'save_rule', handler: () => ({}) }];
  const list = tasks.tools({ ...ctx, turnTools });
  return { pending, calls, tool: name => list.find(x => x.name === name).handler };
}

test('identical tasks deduplicate within their own conversation without sharing another chat result',async t=>{
 const tasks=registry(t),wait=later(),options={tool:'get_funding',args:{symbol:'ETH'},run:()=>wait.promise,provenance:{class:'orchestrator'}};
 const first=tasks.start({...options,threadId:'chat-a'}),same=tasks.start({...options,threadId:'chat-a'}),other=tasks.start({...options,threadId:'chat-b'});
 assert.equal(first.id,same.id);assert.equal(same.deduplicated,true);assert.notEqual(first.id,other.id);
 wait.resolve({kind:'funding',rate:0.01});await Promise.all([tasks.settled(first.id),tasks.settled(other.id)]);
});

test('task tools cannot list, read, steer or cancel another conversation tasks',async t=>{
 const tasks=registry(t),wait=later(),a=tasks.start({tool:'get_funding',threadId:'chat-a',run:()=>wait.promise,provenance:{class:'orchestrator'}}),b=tasks.start({tool:'get_funding',threadId:'chat-b',run:()=>wait.promise,provenance:{class:'orchestrator'}});
 const tools=tasks.tools({threadId:'chat-a'}),call=name=>tools.find(t=>t.name===name).handler;
 assert.deepEqual(call('list_async_tasks')({}).tasks.map(t=>t.id),[a.id]);
 await assert.rejects(call('check_async_task')({task_id:b.id}),/this conversation/);
 assert.throws(()=>call('update_async_task')({task_id:b.id,args:{}}),/this conversation/);assert.throws(()=>call('cancel_async_task')({task_id:b.id}),/this conversation/);assert.equal(tasks.get(b.id).status,'running');
 wait.resolve({kind:'funding'});await Promise.all([tasks.settled(a.id),tasks.settled(b.id)]);
});

test('child definitions are prepared while queued and restored without bypassing the concurrency limit',async t=>{
 const dir=home(t),prepared=[],running=later();let tasks=createAsyncTasks({home:dir,limit:1}),closed=false,restoredRuns=0;
 try{
  const tools=tasks.tools({threadId:'chat',runAgent:()=>running.promise,prepareAgent:definition=>prepared.push(definition)}),start=tools.find(t=>t.name==='start_async_task').handler;
  const first=start({kind:'agent',brief:'Read first'}).task,second=start({kind:'agent',brief:'Read second'}).task;
  assert.deepEqual(prepared.map(t=>t.taskId),[first.id,second.id]);assert.equal(tasks.get(second.id).status,'queued');
  tasks.close();closed=true;tasks=createAsyncTasks({home:dir,limit:1});closed=false;
  const recovered=later();tasks.restoreAgent({id:first.id,promise:recovered.promise,evidence:null,controller:new AbortController()});
  tasks.restoreQueuedAgent({id:second.id,run:()=>{restoredRuns++;return {kind:'agent_answer',answer:'Retained second result'};},evidence:null});
  assert.equal(restoredRuns,0);assert.equal(tasks.get(second.id).status,'queued');recovered.resolve({kind:'agent_answer',answer:'Retained first result'});await tasks.settled(first.id);await tasks.settled(second.id);assert.equal(restoredRuns,1);assert.equal(tasks.get(second.id).status,'done');
 }finally{if(!closed)tasks.close();}
});

test('a read past its deadline becomes a running task with the turn\'s provenance and trigger; its result is an evidence handle', async t => {
  const dir = home(t), ctx = turn(), calls = createSourceCalls({ home: dir, tools: ['search_polymarket'], deadlineMs: 30, maxDeadlineMs: 300 }).forTurn(ctx);
  t.after(() => calls.close());
  const read = later(); let asked = 0;
  const partial = await calls.call('search_polymarket', { query: 'fed' }, () => { asked++; return read.promise; });
  assert.deepEqual([partial.partial, partial.status], [true, 'running']);
  assert.match(partial.error.message, new RegExp(`background task ${partial.task_id}; check_async_task with that id`));
  const running = calls.tasks.get(partial.task_id);
  assert.deepEqual([running.status, running.provenance.class, running.provenance.thread_id, running.trigger.kind], ['running', 'deadline', 'thread-1', 'user_message']);
  read.resolve(rpc({ kind: 'polymarket_search', markets: [{ question: 'Fed cut in December?', price: 0.62 }] }));
  const done = await calls.tasks.settled(partial.task_id);
  assert.equal(done.status, 'done');
  assert.match(done.evidence_id, /^ev_/);
  assert.equal(ctx.evidence.rows.get(done.evidence_id).thread_id, 'thread-1');
  assert.ok(done.summary.length <= 600 && done.summary.includes('Fed cut'), 'a bounded summary, not the payload inline');
  const checked = await calls.tasks.tools(ctx).find(x => x.name === 'check_async_task').handler({ task_id: partial.task_id });
  assert.deepEqual([checked.kind, checked.markets[0].price, checked.task.id], ['polymarket_search', 0.62, partial.task_id]);
  assert.equal(asked, 1, 'the source is asked once; the result is read back from evidence');
});

test(`at most ${LIMIT} tasks run at once; the rest queue and start in order as running ones finish`, async t => {
  const tasks = registry(t), { pending, tool } = taskTools(tasks, turn());
  const ids = [1, 2, 3, 4, 5].map(n => tool('start_async_task')({ tool: 'get_funding', args: { coin: `C${n}` } }).task.id);
  assert.deepEqual(ids.map(id => tasks.get(id).status), ['running', 'running', 'running', 'running', 'queued']);
  pending[0].resolve({ kind: 'funding', rate: 0.0001 });
  await tasks.settled(ids[0]);
  assert.deepEqual([tasks.get(ids[0]).status, tasks.get(ids[4]).status], ['done', 'running']);
});

test('starting an identical queued or running task returns it instead of a second one', async t => {
  const tasks = registry(t), { calls, tool } = taskTools(tasks, turn());
  const first = tool('start_async_task')({ tool: 'get_funding', args: { coin: 'BTC', venue: 'hl' } }).task;
  const again = tool('start_async_task')({ tool: 'get_funding', args: { venue: 'hl', coin: 'BTC' } }).task;
  assert.deepEqual([again.id, again.deduplicated, calls.length], [first.id, true, 1]);
});

test('cancel aborts a running task, drops a queued one, and a cancelled task never emits a result', async t => {
  const tasks = registry(t, { limit: 1 }), { pending, calls, tool } = taskTools(tasks, turn());
  const running = tool('start_async_task')({ tool: 'get_funding', args: { coin: 'BTC' } }).task, queued = tool('start_async_task')({ tool: 'get_book', args: { coin: 'ETH' } }).task;
  assert.equal(tool('cancel_async_task')({ task_id: queued.id }).task.status, 'cancelled');
  assert.equal(tool('cancel_async_task')({ task_id: running.id }).task.status, 'cancelled');
  assert.equal(calls[0].signal.aborted, true, 'the running call\'s signal is aborted');
  pending[0].resolve({ kind: 'funding', rate: 1 });
  await tasks.settled(running.id);
  const after = await tool('check_async_task')({ task_id: running.id });
  assert.deepEqual([after.task.status, after.task.evidence_id, calls.length], ['cancelled', undefined, 1], 'no result stored; the queued task never ran');
});

test('steering: interrupt restarts with corrected args and marks the old run superseded; enqueue waits for the task to end', async t => {
  const tasks = registry(t), { pending, calls, tool } = taskTools(tasks, turn());
  const first = tool('start_async_task')({ tool: 'get_book', args: { coin: 'BTC', venue: 'backpack' } }).task;
  const restarted = tool('update_async_task')({ task_id: first.id, args: { venue: 'hyperliquid' } }).task;
  assert.deepEqual([tasks.get(first.id).status, tasks.get(first.id).superseded_by, restarted.args], ['superseded', restarted.id, { coin: 'BTC', venue: 'hyperliquid' }]);
  assert.equal(restarted.provenance.via, 'update_async_task:interrupt');
  const follow = tool('update_async_task')({ task_id: restarted.id, args: { days: 7 }, update_strategy: 'enqueue' }).task;
  assert.deepEqual([follow.status, follow.after], ['queued', restarted.id]);
  pending[1].resolve({ kind: 'book', bids: [] });
  await tasks.settled(restarted.id);
  assert.equal(tasks.get(follow.id).status, 'running');
  assert.deepEqual(calls.at(-1).args, { coin: 'BTC', venue: 'hyperliquid', days: 7 });
});

test('a restart marks queued and running tasks lost, never done, and nothing re-runs; the store is 0600', async t => {
  const dir = home(t), first = createAsyncTasks({ home: dir, limit: 1 });
  const a = first.start({ tool: 'get_funding', args: {}, run: () => new Promise(() => {}), provenance: { class: 'orchestrator' } }), b = first.start({ tool: 'get_book', args: {}, run: () => ({}), provenance: { class: 'orchestrator' } });
  assert.deepEqual([a.status, b.status], ['running', 'queued']);
  first.close();
  const second = createAsyncTasks({ home: dir });
  t.after(() => second.close());
  assert.deepEqual([second.get(a.id).status, second.get(b.id).status], ['lost', 'lost']);
  assert.match(second.get(a.id).note, /not re-run/);
  assert.equal(statSync(join(dir, 'async-tasks.sqlite')).mode & 0o777, 0o600);
});

test('a task runs only a read-only tool the turn can call; without a runner, subagents are refused', async t => {
  const tasks = registry(t), { tool } = taskTools(tasks, turn());
  assert.throws(() => tool('start_async_task')({ tool: 'save_rule' }), /not a read-only tool/);
  assert.throws(() => tool('start_async_task')({ tool: 'place_order' }), /not a tool this turn can call/);
  assert.throws(() => tool('start_async_task')({ kind: 'agent', brief: 'Compare funding.' }), /subagents are not available/);
  await assert.rejects(tool('check_async_task')({ task_id: '../etc' }), /looks like task_ followed by 12 hex/);
});

test('a failing task is failed with its error and no evidence', async t => {
  const tasks = registry(t), { tool } = taskTools(tasks, turn(), []);
  const id = tasks.start({ tool: 'get_funding', threadId:'thread-1', run: async () => { throw new Error('HTTP 503 from venue'); }, provenance: { class: 'orchestrator' } }).id;
  const t2 = await tasks.settled(id);
  assert.deepEqual([t2.status, t2.error, t2.evidence_id], ['failed', 'HTTP 503 from venue', undefined]);
  assert.match((await tool('check_async_task')({ task_id: id })).note, /failed: HTTP 503 from venue/);
});

test('without a registry the timeout still returns at once and names no task', async t => {
  const calls = createSourceCalls({ home: home(t), tools: ['search_polymarket'], deadlineMs: 30, tasks: null });
  t.after(() => calls.close());
  const r = await calls.call('search_polymarket', {}, () => new Promise(() => {}));
  assert.equal(r.task_id, undefined);
  assert.match(r.error.message, /keeps running in the background; ask again shortly/);
  assert.equal(calls.taskTools([{ name: 'x' }]).length, 1, 'no task tools without a registry');
});

test('report-back: every state change is heard, the in-flight slice lists open tasks, and a finished task is delivered once', async t => {
  const tasks = registry(t, { limit: 1 }), seen = [], { pending, tool } = taskTools(tasks, turn());
  const stop = tasks.subscribe(x => seen.push(`${x.id.slice(-4)}:${x.status}`));
  const a = tool('start_async_task')({ tool: 'get_funding', args: { coin: 'BTC' }, name: 'btc funding' }).task, b = tool('start_async_task')({ tool: 'get_book', args: { coin: 'ETH' } }).task;
  assert.deepEqual(tasks.inFlight().map(l => l.split(' for ')[0]).sort(), [`${a.id} "btc funding" get_funding running`, `${b.id} get_book queued`].sort());
  pending[0].resolve({ kind: 'funding', rate: 0.0001 });
  await tasks.settled(a.id);
  assert.deepEqual(seen.slice(0, 4), [`${a.id.slice(-4)}:queued`, `${a.id.slice(-4)}:running`, `${b.id.slice(-4)}:queued`, `${a.id.slice(-4)}:done`]);
  assert.deepEqual(tasks.deliver('other-thread'), [], 'only to its own thread');
  const notes = tasks.deliver('thread-1');
  assert.equal(notes.length, 1);
  assert.match(notes[0], new RegExp(`^Background task ${a.id} \\(get_funding\\) finished: .*check_async_task ${a.id} returns the full result`));
  assert.deepEqual(tasks.deliver('thread-1'), [], 'delivered once');
  stop();
  pending[1].resolve({ kind: 'book' });
  await tasks.settled(b.id);
  await tool('check_async_task')({ task_id: b.id });
  assert.deepEqual(tasks.deliver('thread-1'), [], 'a task the model already checked is not delivered again');
  assert.ok(!seen.some(s => s.startsWith(`${b.id.slice(-4)}:done`)), 'an unsubscribed listener hears nothing');
});

/** A runAgent stand-in that records each subagent run and lets the test finish it. */
function subagents() {
  const runs = [];
  const runAgent = ({ brief, tools, signal, threadId }) => { const d = later(); runs.push({ brief, tools: tools.map(t => t.name), signal, threadId, finish: d.resolve }); return d.promise; };
  return { runs, runAgent };
}
function agentTools(tasks, runAgent) {
  const turnTools = [{ name: 'get_funding', annotations: { readOnlyHint: true }, handler: () => ({}) }, { name: 'save_rule', handler: () => ({}) }, { name: 'check_async_task', annotations: { readOnlyHint: true }, handler: () => ({}) }];
  const list = tasks.tools({ ...turn(), turnTools, runAgent });
  return name => list.find(x => x.name === name).handler;
}

test('a subagent task runs a nested turn on a child thread with only the parent\'s read-only tools, and its answer is the result', async t => {
  const tasks = registry(t), { runs, runAgent } = subagents(), tool = agentTools(tasks, runAgent);
  const task = tool('start_async_task')({ kind: 'agent', brief: 'Compare BTC funding on two venues.', name: 'funding compare' }).task;
  assert.deepEqual([task.kind, task.tool, task.args, task.status], ['agent', 'agent', { brief: 'Compare BTC funding on two venues.' }, 'running']);
  assert.deepEqual([runs[0].brief, runs[0].threadId, runs[0].tools], ['Compare BTC funding on two venues.', `thread-1:${task.id}`, ['get_funding']], 'no write tools and no task tools: one level deep');
  runs[0].finish('Hyperliquid ran above Binance.');
  await tasks.settled(task.id);
  const result = await tool('check_async_task')({ task_id: task.id });
  assert.deepEqual([result.kind, result.answer, result.brief], ['agent_answer', 'Hyperliquid ran above Binance.', 'Compare BTC funding on two venues.']);
  assert.throws(() => agentTools(registry(t), null)('start_async_task')({ kind: 'agent', brief: 'x' }), /subagents are not available/);
  assert.throws(() => tool('start_async_task')({ kind: 'agent', brief: '' }), /needs a brief/);
});

test('steering a subagent: interrupt aborts it and restarts with the correction; enqueue runs after it, seeing its result', async t => {
  const tasks = registry(t), { runs, runAgent } = subagents(), tool = agentTools(tasks, runAgent);
  const first = tool('start_async_task')({ kind: 'agent', brief: 'Compare BTC funding on Backpack and Hyperliquid.' }).task;
  const restarted = tool('update_async_task')({ task_id: first.id, instruction: 'Use Binance, not Backpack.' }).task;
  assert.equal(runs[0].signal.aborted, true, 'the interrupted run is aborted');
  assert.deepEqual([tasks.get(first.id).status, restarted.kind], ['superseded', 'agent']);
  assert.equal(runs[1].brief, 'Compare BTC funding on Backpack and Hyperliquid.\n\nSteering from the desk: Use Binance, not Backpack.');
  const follow = tool('update_async_task')({ task_id: restarted.id, instruction: 'Now do the same for ETH.', update_strategy: 'enqueue' }).task;
  assert.deepEqual([follow.status, runs.length], ['queued', 2], 'the follow-up waits');
  runs[1].finish('Binance ran above Hyperliquid.');
  await tasks.settled(restarted.id);
  assert.equal(tasks.get(follow.id).status, 'running');
  assert.match(runs[2].brief, new RegExp(`^Now do the same for ETH\\.\\n\\nEarlier result \\(task ${restarted.id}, done\\): .*Binance ran above Hyperliquid`));
  assert.throws(() => tool('update_async_task')({ task_id: restarted.id, instruction: '' }), /needs a instruction|needs an? instruction/);
});

test('a tool task is steered with args, not an instruction', async t => {
  const tasks = registry(t), { tool } = taskTools(tasks, turn());
  const task = tool('start_async_task')({ tool: 'get_funding', args: { coin: 'BTC' } }).task;
  assert.throws(() => tool('update_async_task')({ task_id: task.id, instruction: 'use ETH' }), /steered with corrected args/);
});

test('a subagent\'s figures are citable in the parent turn: its answer carries its tool results, which the claim checker verifies', async t => {
  const tasks = registry(t), { runs, runAgent } = subagents(), tool = agentTools(tasks, runAgent);
  const task = tool('start_async_task')({ kind: 'agent', brief: 'Read BTC on Hyperliquid.' }).task;
  runs[0].finish({ answer: 'BTC marked at 64,250.5.', calls: [{ tool: 'get_funding', args: { coin: 'BTC' }, payload: { kind: 'perp_funding', mark_px: 64250.5 } }, { tool: 'get_book', args: {}, payload: { error: 'HTTP 503' } }] });
  await tasks.settled(task.id);
  const result = await tool('check_async_task')({ task_id: task.id });
  assert.deepEqual(result.sources, [{ tool: 'get_funding', args: { coin: 'BTC' }, result: { kind: 'perp_funding', mark_px: 64250.5 } }], 'tool results kept, failed calls dropped');
  const refs = createNumericReferences();
  refs.add('check_async_task', result);
  const { text, stats } = await checkClaims('The subagent saw BTC marked at 64,250.5 on Hyperliquid.', { refs });
  assert.deepEqual([stats.unverified, stats.mechanical], [0, 1], 'the figure verifies against the subagent\'s tool result');
  assert.match(text, /64250\.5 \(check_async_task: sources\[0\]\.result\.mark_px\)/);
});

test('live progress: a running subagent\'s step reaches listeners (throttled, last text wins), clears when it ends, and streams as NDJSON', async t => {
  let clock = 1_000_000;
  const tasks = registry(t, { now: () => clock }), { runs, runAgent } = subagents(), tool = agentTools(tasks, runAgent), heard = [];
  tasks.subscribe(x => { if (x.progress) heard.push(x.progress); });
  const task = tool('start_async_task')({ kind: 'agent', brief: `Compare funding. ${'Cite every figure. '.repeat(60)}` }).task;
  const lines = [], ended = later();
  tasks.eventStream(task.id, line => lines.push(JSON.parse(line)), () => ended.resolve());
  runs[0].progress = line => tasks.progress(task.id, line);
  tasks.progress(task.id, 'Reading funding');
  tasks.progress(task.id, 'Writing: BTC ran');
  tasks.progress(task.id, 'Writing: BTC ran above ETH');
  assert.deepEqual(heard, ['Reading funding'], 'a burst is throttled');
  clock += 300;
  await new Promise(r => setTimeout(r, 300));
  assert.deepEqual(heard, ['Reading funding', 'Writing: BTC ran above ETH'], 'the last text lands after the throttle window');
  assert.equal(tasks.get(task.id).progress, 'Writing: BTC ran above ETH');
  runs[0].finish({ answer: 'BTC ran above ETH.' });
  await tasks.settled(task.id);
  await ended.promise;
  assert.equal(tasks.get(task.id).progress, undefined, 'progress clears when the task ends');
  assert.equal(tasks.get(task.id).result, 'BTC ran above ETH.', 'a settled subagent shows its answer as its result line');
  assert.deepEqual([lines[0].status, lines.at(-1).status], ['running', 'done'], 'the stream starts with the current state and ends with the last');
  assert.ok(lines.some(l => l.progress === 'Reading funding'), 'progress is in the stream');
  tasks.progress(task.id, 'late');
  assert.equal(tasks.get(task.id).progress, undefined, 'progress for a finished task is ignored');
});

test('the subagent runner receives a progress callback bound to its task', async t => {
  const tasks = registry(t), seen = [];
  const tool = agentTools(tasks, ({ progress }) => { progress('Reading funding'); seen.push(true); return new Promise(() => {}); });
  const task = tool('start_async_task')({ kind: 'agent', brief: 'Compare funding.' }).task;
  assert.deepEqual([seen.length, tasks.get(task.id).progress], [1, 'Reading funding']);
});

test('a turn can wait for its task: check_async_task with wait_seconds returns the result once it lands', async t => {
  const tasks = registry(t), { pending, tool } = taskTools(tasks, turn());
  const task = tool('start_async_task')({ tool: 'get_funding', args: { coin: 'BTC' } }).task;
  setTimeout(() => pending[0].resolve({ kind: 'funding', rate: 0.0001 }), 150);
  const started = Date.now(), result = await tool('check_async_task')({ task_id: task.id, wait_seconds: 5 });
  assert.deepEqual([result.kind, result.task.status], ['funding', 'done'], 'it waited for the result');
  assert.ok(Date.now() - started < 3000, 'and returned as soon as it landed');
});

test('a landed task wakes its chat once, only for its thread, only when a person started it', async t => {
  const tasks = registry(t), { pending, tool } = taskTools(tasks, turn());
  const task = tool('start_async_task')({ tool: 'get_funding', args: { coin: 'BTC' } }).task;
  assert.throws(() => tasks.wakeFor('thread-1', task.id), /is running/);
  pending[0].resolve({ kind: 'funding', rate: 0.0001 });
  await tasks.settled(task.id);
  assert.throws(() => tasks.wakeFor('other-thread', task.id), /No such task in this conversation/);
  const w = tasks.wakeFor('thread-1', task.id);
  assert.deepEqual(w, { task_id: task.id, question: `Background task ${task.id} (get_funding) finished. Tell me what it found.` });
  assert.equal(tasks.get(task.id).reported, true);
  assert.throws(() => tasks.wakeFor('thread-1', task.id), /already reported/, 'once');
  const chained = registry(t), cTools = taskTools(chained, { ...turn(), trigger: { kind: 'task_event', task_id: task.id } });
  const child = cTools.tool('start_async_task')({ tool: 'get_book', args: {} }).task;
  cTools.pending[0].resolve({ kind: 'book' });
  await chained.settled(child.id);
  assert.throws(() => chained.wakeFor('thread-1', child.id), /started by a person/, 'a task started by a wake turn never wakes the chat again');
});

test('a result that cannot be retained fails visibly and releases its queue slot', async t => {
  const tasks = registry(t, { limit: 1 }), next = later(), observed = [];
  tasks.subscribe(task => observed.push({ id: task.id, status: task.status, evidence_id: task.evidence_id }));
  const failed = tasks.start({ tool: 'get_funding', args: { coin: 'BTC' }, threadId: 'storage-failure',
    trigger: { kind: 'user_message', at: 1 }, provenance: { class: 'orchestrator' },
    evidence: { put: () => { throw new Error('injected evidence retention failure'); } }, run: () => next.promise });
  let followingCalls = 0;
  const following = tasks.start({ tool: 'get_book', provenance: { class: 'orchestrator' }, evidence: evidenceStore(),
    run: async () => { followingCalls++; return { bids: [] }; } });
  assert.equal(following.status, 'queued');
  next.resolve({ rate: 0.0001 });
  const result = await tasks.settled(failed.id);
  assert.equal(result.status, 'failed');
  assert.match(result.error, /injected evidence retention failure/);
  assert.equal(result.evidence_id, undefined);
  assert.ok(Number.isFinite(result.finished_at));
  assert.equal(followingCalls, 1);
  assert.equal((await tasks.settled(following.id)).status, 'done');
  assert.ok(observed.some(e => e.id === failed.id && e.status === 'failed'));
  assert.ok(!observed.some(e => e.id === failed.id && e.status === 'done'));
  assert.match(tasks.deliver('storage-failure')[0], /failed:.*retention failure/);
});
