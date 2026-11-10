// Async tasks (brief §15 steps 1–2): a source read past its deadline is detached into a background task whose result
// task_result returns later, without asking the source again. Tested through createSourceCalls and the task tools.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createSourceCalls } from '../latency/source-calls.mjs';
import { createAsyncTasks } from '../latency/async-tasks.mjs';

const ok = data => ({ jsonrpc: '2.0', id: 1, result: { content: [{ type: 'text', text: 'ok' }], structuredContent: data } });
const later = () => { let resolve, reject; const promise = new Promise((a, b) => { resolve = a; reject = b; }); return { promise, resolve, reject }; };
const home = t => { const dir = mkdtempSync(join(tmpdir(), 'async-tasks-')); t.after(() => rmSync(dir, { recursive: true, force: true })); return dir; };
function sources(t, dir = home(t), options = {}) {
  const calls = createSourceCalls({ home: dir, tools: ['search_polymarket'], deadlineMs: 30, maxDeadlineMs: 300, ...options });
  t.after(() => calls.close());
  const tool = name => calls.tasks.tools().find(x => x.name === name).handler;
  return { calls, dir, tool };
}

test('a read past its deadline becomes a task; the turn gets its id and task_result returns what the read found', async t => {
  const { calls, tool } = sources(t), read = later();
  let asked = 0;
  const partial = await calls.call('search_polymarket', { query: 'fed' }, () => { asked++; return read.promise; });
  assert.equal(partial.partial, true);
  assert.match(partial.task_id, /^task_[0-9a-f]{12}$/);
  assert.match(partial.error.message, new RegExp(`timed out after 0.03 s .*background task ${partial.task_id}; task_result with that id`));
  assert.equal((await tool('task_result')({ id: partial.task_id })).note, `No result for ${partial.task_id}: still running after 0 s; check again shortly.`);
  read.resolve(ok({ kind: 'polymarket_search', markets: [{ question: 'Fed cut in December?', price: 0.62 }] }));
  const settled = await calls.tasks.settled(partial.task_id);
  assert.equal(settled.status, 'done');
  const result = await tool('task_result')({ id: partial.task_id });
  assert.deepEqual([result.kind, result.markets[0].price, result.task.id, result.task.tool, result.task.args], ['polymarket_search', 0.62, partial.task_id, 'search_polymarket', { query: 'fed' }]);
  assert.equal(asked, 1, 'the source is asked once; the result comes from the task');
  assert.deepEqual((await tool('task_status')({})).tasks.map(x => [x.id, x.status]), [[partial.task_id, 'done']]);
});

test('a detached read that fails is marked failed, with its error', async t => {
  const { calls, tool } = sources(t), read = later();
  const { task_id } = await calls.call('search_polymarket', {}, () => read.promise);
  read.resolve({ jsonrpc: '2.0', id: 1, error: { message: 'HTTP 503 from gamma' } });
  assert.deepEqual([(await calls.tasks.settled(task_id)).status, (await calls.tasks.settled(task_id)).error], ['failed', 'HTTP 503 from gamma']);
  assert.match((await tool('task_result')({ id: task_id })).note, /the read failed: HTTP 503 from gamma/);
});

test('a read that answers within its deadline leaves no task', async t => {
  const { calls } = sources(t);
  const r = await calls.call('search_polymarket', {}, async () => ok({ kind: 'x' }));
  assert.equal(r.result.structuredContent.kind, 'x');
  assert.deepEqual(calls.tasks.list(), []);
});

test('a restart marks running tasks lost, never done; the store is 0600', async t => {
  const dir = home(t), first = createAsyncTasks({ home: dir });
  const id = first.detach({ tool: 'search_polymarket', args: { query: 'x' }, promise: new Promise(() => {}) });
  first.close();
  const second = createAsyncTasks({ home: dir });
  t.after(() => second.close());
  assert.deepEqual([second.get(id).status, second.get(id).note], ['lost', 'the workspace stopped before the read finished']);
  assert.equal(statSync(join(dir, 'async-tasks.sqlite')).mode & 0o777, 0o600);
});

test('a result over the size limit is kept as done with no payload, saying so', async t => {
  const tasks = createAsyncTasks({ home: home(t), maxResultBytes: 100 });
  t.after(() => tasks.close());
  const id = tasks.detach({ tool: 'search_polymarket', promise: Promise.resolve(ok({ kind: 'big', text: 'x'.repeat(200) })) });
  const done = await tasks.settled(id);
  assert.equal(done.status, 'done');
  assert.match(done.note, /over the 100-byte limit, so it was not kept/);
  assert.equal(tasks.tools().find(x => x.name === 'task_result').handler({ id }).kind, 'task_status');
});

test('task tools refuse a malformed or unknown id', async t => {
  const { tool } = sources(t);
  assert.throws(() => tool('task_result')({ id: '../etc' }), /looks like task_ followed by 12 hex/);
  assert.throws(() => tool('task_status')({ id: 'task_000000000000' }), /No task task_000000000000/);
});

test('without a registry the timeout still returns at once and names no task', async t => {
  const { calls } = sources(t, home(t), { tasks: null });
  const r = await calls.call('search_polymarket', {}, () => new Promise(() => {}));
  assert.equal(r.task_id, undefined);
  assert.match(r.error.message, /keeps running in the background; ask again shortly/);
});
