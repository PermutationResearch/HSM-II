import assert from "node:assert/strict";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { byteLength, Memory } from "./memory.mjs";
import { MAX_TREE_LINES, memoryTreeOpenUI } from "./memory-tree-visual.mjs";
import { listenHttp } from "./http-host.mjs";

async function tempPath(t) {
  const dir = await mkdtemp(join(tmpdir(), "companyos-memory-tree-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  return join(dir, "memory.sqlite");
}

const reply = (text) => ({ role: "assistant", content: [{ type: "text", text }] });
const messages = (count, size = 80) => Array.from({ length: count }, (_, i) => ({ kind: "user", text: `m${i} ${"x".repeat(size)}`, entry: 100 + i }));

function countingCompressor() {
  const calls = [];
  let n = 0;
  return { calls, summarize: async (request) => { calls.push(request); await new Promise(resolve => setImmediate(resolve)); return reply(`summary ${n++} ${"y".repeat(20)}`); } };
}

test("a snapshot tiles the whole log, reports real sizes, and costs no model call", async (t) => {
  const path = await tempPath(t);
  const compressor = countingCompressor();
  const memory = Memory.open(path, { summarize: compressor.summarize, limits: { node: 64, view: 300 } });
  t.after(() => memory.close());
  memory.append(messages(12), 111);
  await memory.settle();
  const before = compressor.calls.length;

  const snapshot = memory.snapshot({ excerpt: 10 });

  assert.equal(compressor.calls.length, before, "a snapshot must not call the compressor");
  assert.equal(snapshot.messages, 12);
  assert.equal(snapshot.view.bytes, memory.viewBytes(), "view bytes must be the budgeted <chat> size");
  assert.equal(snapshot.view.limit, 300);
  let next = 0;
  for (const line of snapshot.view.lines) {
    assert.equal(line.first, next, "view lines must tile the log without gaps");
    assert.equal(line.last - line.first + 1, 2 ** line.l, "a level-l line covers 2^l messages");
    assert.equal(line.state, "built");
    assert.ok(byteLength(line.summary) <= 10, "summary excerpts are capped in bytes");
    next = line.last + 1;
  }
  assert.equal(next, 12, "the view must cover every message");
  assert.ok(snapshot.view.lines.some(line => line.l > 0), "the 300-byte budget forces at least one merged line");
  assert.equal(snapshot.levels[0], 12, "every message has a leaf node");
});

test("a node with a compressor call in flight is building; later nodes are waiting", async (t) => {
  const path = await tempPath(t);
  let release;
  const gate = new Promise(resolve => { release = resolve; });
  let started;
  const inFlight = new Promise(resolve => { started = resolve; });
  const summarize = async () => { started(); await gate; return reply("late summary"); };
  const memory = Memory.open(path, { summarize, limits: { node: 8, view: 100_000 } });
  t.after(() => { release(); return memory.close(); });
  memory.append(messages(3), 102);
  await inFlight;

  const states = memory.snapshot().view.lines.map(line => line.state);

  assert.equal(states[0], "building", "the node whose compressor call is running shows as building");
  assert.deepEqual(states.slice(1), ["waiting", "waiting"], "nodes not yet started show as waiting");
});

test("a failed node shows as failed while it waits to retry, not as building", async (t) => {
  const path = await tempPath(t);
  let failed;
  const failure = new Promise(resolve => { failed = resolve; });
  const memory = Memory.open(path, {
    summarize: async () => { throw new Error("compressor down"); },
    limits: { node: 8, view: 100_000, retryMs: 60_000 },
    onEvent: event => { if (event.type === "failure") failed(event); },
  });
  t.after(() => memory.close());
  memory.append(messages(2), 101);
  const event = await failure;

  const line = memory.snapshot().view.lines.find(item => item.first === event.i);

  assert.equal(line.state, "failed", "the retry keeps the node busy, but the snapshot must report the failure");
});

test("the visual generator draws the view and refuses to silently drop lines", () => {
  assert.equal(memoryTreeOpenUI({ messages: 0, view: { bytes: 15, limit: 100, lines: [] } }), null, "an empty memory has nothing to draw");
  const snapshot = {
    messages: 3,
    view: { bytes: 90, limit: 300, lines: [
      { l: 1, i: 0, first: 0, last: 1, state: "built", bytes: 40, summary: 'said "hi"\nthen left' },
      { l: 0, i: 2, first: 2, last: 2, state: "waiting", bytes: null, summary: null },
    ] },
  };
  const source = memoryTreeOpenUI(snapshot);
  assert.match(source, /^root = Stack\(\[MemoryTree\("Chat memory", 3, 90, 300, \[/);
  assert.match(source, /\{first: 0, last: 1, level: 1, state: "built", bytes: 40, summary: "said \\"hi\\"\\nthen left"\}/, "summary text must be escaped, not spliced");
  assert.match(source, /\{first: 2, last: 2, level: 0, state: "waiting"\}/, "unbuilt lines omit size and summary");
  assert.match(source, /1 not summarized yet/);
  const tooMany = { messages: MAX_TREE_LINES + 1, view: { bytes: 1, limit: 1, lines: Array.from({ length: MAX_TREE_LINES + 1 }, (_, i) => ({ l: 0, i, first: i, last: i, state: "built" })) } };
  assert.throws(() => memoryTreeOpenUI(tooMany), /at most 800/);
});

test("GET /memory/tree is authenticated and returns the snapshot with its visual", async (t) => {
  const tree = { messages: 1, view: { bytes: 30, limit: 300, lines: [{ l: 0, i: 0, first: 0, last: 0, state: "built", bytes: 9, summary: "summary 0" }] }, compact: { bytes: 20, limit: 100, lines: [] }, levels: [1] };
  const token = "memory-tree-test-token";
  const withMemory = await listenHttp({ memoryTree: () => tree }, { token, port: 0 });
  const withoutMemory = await listenHttp({ memoryTree: () => undefined }, { token, port: 0 });
  t.after(() => Promise.all([withMemory.close(), withoutMemory.close()]));
  const url = server => `http://127.0.0.1:${server.address.port}/memory/tree`;
  const headers = { authorization: `Bearer ${token}` };

  assert.equal((await fetch(url(withMemory))).status, 401, "the tree must not be readable without the token");
  const ok = await fetch(url(withMemory), { headers });
  assert.equal(ok.status, 200);
  const body = await ok.json();
  assert.deepEqual(body.tree, tree);
  assert.equal(body.openui, memoryTreeOpenUI(tree));
  assert.equal((await fetch(url(withoutMemory), { headers })).status, 404);
});
