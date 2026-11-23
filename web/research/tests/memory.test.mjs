// The research chat's own memory (web/research/memory/), tested with the cases copied from services/companyos-durable/memory.test.mjs at c9f7c21a8.
import assert from "node:assert/strict";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { byteLength, capText, cutBytes, FALLBACK_MARK, Memory, PLACEHOLDER } from "../memory/memory.mjs";
import { mostDuePair } from "../memory/memory-core.mjs";
import { NODE_BYTES, SCALE } from "../memory/prompts.mjs";

async function tempPath(t) {
  const dir = await mkdtemp(join(tmpdir(), "companyos-memory-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  return join(dir, "memory.sqlite");
}

const reply = (text) => ({ role: "assistant", content: [{ type: "text", text }] });
const stepOf = (request) => request.messages[0].content[1].text;

/** Deterministic compressor: "C<n>" for a message, "M(a,b)"-style for a merge, recording every request. */
function fakeCompressor() {
  const calls = [];
  let n = 0;
  const summarize = async (request) => {
    calls.push(request);
    await new Promise(resolve => setImmediate(resolve));
    const step = stepOf(request);
    if (step.includes("Merge these two lines")) {
      const [a, b] = step.split("\n").slice(-2);
      return reply(`merged[${a.slice(0, 20)}|${b.slice(0, 20)}]`);
    }
    return reply(`summary ${n++}`);
  };
  return { calls, summarize };
}

const long = (label, size = 200) => `${label} ${"x".repeat(size)}`;

test("the scale line is exactly the node size", () => {
  assert.equal(byteLength(SCALE), NODE_BYTES);
});

test("short messages and pairs that fit are free nodes, kept word for word", async (t) => {
  const { calls, summarize } = fakeCompressor();
  const memory = Memory.open(await tempPath(t), { summarize });
  t.after(() => memory.close());
  memory.append([{ kind: "user", text: "keep the schema" }, { kind: "talk", text: "ok" }]);
  await memory.settle();
  assert.equal(memory.text(0, 0), "user: keep the schema");
  assert.equal(memory.text(1, 0), "user: keep the schema\ntalk: ok", "a pair that fits merges without a model call");
  assert.equal(calls.length, 0);
});

test("long messages are compressed one at a time, in order, with bare context and no ids", async (t) => {
  const { calls, summarize } = fakeCompressor();
  const memory = Memory.open(await tempPath(t), { summarize, limits: { node: 64 } });
  t.after(() => memory.close());
  memory.append([{ kind: "user", text: long("first") }, { kind: "echo", text: long("second") }, { kind: "talk", text: long("third") }]);
  await memory.settle();
  const compressions = calls.filter(call => stepOf(call).includes("Compress this message"));
  assert.deepEqual(compressions.map(call => stepOf(call).split("\n").at(-1).split(" ")[1]), ["first", "second", "third"],
    "level-0 nodes are built in message order");
  const second = compressions[1].messages[0].content[0].text;
  assert.equal(second, "<chat>\nsummary 0\n</chat>", "context holds only the summarized lines before the message");
  assert.doesNotMatch(second, /\d\+\d\|/, "the compressor never sees ids");
  assert.match(stepOf(compressions[1]), new RegExp(`echo: ${long("second")}$`), "the message goes whole");
  assert.equal(compressions[0].systemPrompt.startsWith("You write the memory of companyos"), true);
});

test("an oversized line gets cut-at-limit feedback; the shortest try is kept, cut to the limit", async (t) => {
  const conversations = [];
  const lines = ["a".repeat(90), "b".repeat(80), "c".repeat(85)];
  const summarize = async (request) => { conversations.push(request.messages); return reply(lines[request.messages.length >> 1]); };
  const memory = Memory.open(await tempPath(t), { summarize, limits: { node: 64, tries: 3 } });
  t.after(() => memory.close());
  memory.append([{ kind: "user", text: long("big") }]);
  await memory.settle();
  assert.equal(memory.text(0, 0), "b".repeat(64), "the shortest try (80 bytes) is cut to the 64-byte limit");
  assert.equal(conversations.length, 3, "stops after `tries` attempts");
  const feedback = conversations[1].at(-1).content[0].text;
  assert.equal(feedback, `That line is 90 bytes; the limit is 64. It must end where it is cut here:\n${"a".repeat(64)}| ← LIMIT`);
  assert.equal(conversations[1][1].role, "assistant", "the retry continues the same conversation");
});

test("a node still over the limit after every try is cut at a character boundary", async (t) => {
  const summarize = async () => reply("€".repeat(40)); // 120 bytes, 3 per character
  const memory = Memory.open(await tempPath(t), { summarize, limits: { node: 64, tries: 2 } });
  t.after(() => memory.close());
  memory.append([{ kind: "user", text: long("big") }]);
  await memory.settle();
  assert.equal(memory.text(0, 0), "€".repeat(21), "63 bytes: the 22nd character would cross the limit");
  assert.ok(byteLength(memory.text(0, 0)) <= 64);
});

test("a failing node is reported on every failed attempt and retried until it succeeds", async (t) => {
  let attempts = 0;
  const events = [];
  const summarize = async () => { if (++attempts < 3) throw new Error("provider down"); return reply("recovered"); };
  const memory = Memory.open(await tempPath(t), { summarize, limits: { node: 64, retryMs: 5 }, onEvent: e => events.push(e) });
  t.after(() => memory.close());
  memory.append([{ kind: "user", text: long("flaky") }]);
  await memory.settle();
  assert.equal(memory.text(0, 0), "recovered");
  assert.equal(attempts, 3);
  assert.deepEqual(events.filter(e => e.type === "failure").map(e => `${e.error.message} ${e.attempt}/${e.attempts}`),
    ["provider down 1/10", "provider down 2/10"], "each failure carries its attempt count");
  assert.deepEqual(events.filter(e => e.type === "fallback"), [], "a node that recovers needs no fallback");
});

/** Fail the test instead of hanging when a settle never resolves. */
const within = (ms, promise, what) => Promise.race([promise,
  new Promise((_, reject) => setTimeout(() => reject(new Error(`${what} did not settle within ${ms} ms`)), ms).unref())]);

test("a node the compressor can never ingest is resolved after `attempts` failures and no longer blocks the chat", async (t) => {
  const events = [];
  const summarize = async (request) => {
    if (stepOf(request).includes("POISON")) throw new Error("context length exceeded");
    return reply("fine");
  };
  const memory = Memory.open(await tempPath(t), {
    summarize, limits: { node: 128, retryMs: 1, attempts: 3 }, onEvent: e => events.push(e),
  });
  t.after(() => memory.close());
  memory.append([{ kind: "user", text: long("POISON", 400) }, { kind: "talk", text: long("after", 400) }]);
  await within(2000, memory.settle(), "settle");
  const poisoned = memory.text(0, 0);
  assert.ok(poisoned.startsWith("user: POISON x"), "the fallback is a cut of the input's head");
  assert.ok(poisoned.endsWith(FALLBACK_MARK), "the fallback is marked as cut");
  assert.ok(byteLength(poisoned) <= 128, `fallback is ${byteLength(poisoned)} bytes`);
  assert.equal(memory.text(0, 1), "fine", "later messages are summarized normally");
  assert.deepEqual(events.filter(e => e.type === "failure").map(e => e.attempt), [1, 2, 3]);
  assert.equal(events.filter(e => e.type === "fallback").length, 1);
  assert.equal(memory.status().failing, 0, "a resolved node is no longer failing");
});

test("a merge of two lines that cannot be merged falls back to the head of both halves", async (t) => {
  const summarize = async (request) => {
    if (stepOf(request).includes("Merge these two lines")) throw new Error("merge refused");
    return reply(request.messages[0].content[1].text.includes("left") ? `left ${"l".repeat(60)}` : `right ${"r".repeat(60)}`);
  };
  const memory = Memory.open(await tempPath(t), { summarize, limits: { node: 100, retryMs: 1, attempts: 2 } });
  t.after(() => memory.close());
  memory.append([{ kind: "user", text: long("left", 200) }, { kind: "user", text: long("right", 200) }]);
  await within(2000, memory.settle(), "settle");
  await within(2000, memory.idle(), "idle");
  const merged = memory.text(1, 0);
  assert.match(merged, /^left l+ right r+ \[cut:/, "both halves survive in the cut");
  assert.ok(byteLength(merged) <= 100, `fallback is ${byteLength(merged)} bytes`);
});

test("an oversized message reaches the compressor capped, with a note of what was cut", async (t) => {
  const requests = [];
  const summarize = async (request) => { requests.push(stepOf(request)); return reply("summary"); };
  const memory = Memory.open(await tempPath(t), { summarize, limits: { node: 64, cap: 1000 } });
  t.after(() => memory.close());
  memory.append([{ kind: "tool", text: `write ${"y".repeat(500_000)}` }]);
  await within(2000, memory.settle(), "settle");
  assert.equal(requests.length, 1);
  assert.ok(requests[0].length < 3000, `the compressor request is ${requests[0].length} characters`);
  assert.match(requests[0], /\[… 499\d{3} characters cut …\]/);
  assert.equal(memory.zoom(0, 1).length > 500_000, true, "the log itself still holds the message whole");
});

test("the view stays under budget, tiles the whole log, and only appends and coarsens", async (t) => {
  const { summarize } = fakeCompressor();
  const memory = Memory.open(await tempPath(t), { summarize, limits: { node: 64, view: 400 } });
  t.after(() => memory.close());
  let previous = [];
  for (let i = 0; i < 40; i++) {
    memory.append([{ kind: i % 2 ? "talk" : "user", text: `message number ${i}` }]);
    await memory.settle();
    await memory.idle(); // a parent still being built may hold the view over budget for a moment
    const view = memory.view.map(part => ({ ...part }));
    let next = 0;
    for (const part of view) {
      assert.equal(memory.start(part), next, `view tiles [0, ${i + 1}) without gaps`);
      next += 2 ** part.l;
    }
    assert.equal(next, i + 1);
    assert.ok(memory.viewBytes() <= 400, `view is ${memory.viewBytes()} bytes at ${i + 1} messages`);
    for (const old of previous) {
      assert.ok(view.some(part => part.l >= old.l && memory.start(part) <= memory.start(old)
        && memory.start(old) < memory.start(part) + 2 ** part.l), `part ${old.l}:${old.i} was never split`);
    }
    previous = view;
  }
  assert.ok(memory.view[0].l > memory.view.at(-1).l, "old messages are coarser than recent ones");
});

test("zoom opens a line into its halves and a message whole; date gives the message time", async (t) => {
  const { summarize } = fakeCompressor();
  const at = new Date("2026-10-05T12:00:00.000Z");
  const memory = Memory.open(await tempPath(t), { summarize, now: () => at });
  t.after(() => memory.close());
  memory.append([0, 1, 2, 3].map(i => ({ kind: "user", text: `line ${i}\nwith newline` })));
  await memory.settle();
  assert.equal(memory.zoom(2, 1), "2+0|user: line 2\nwith newline", "n = 1 returns the message verbatim");
  assert.equal(memory.zoom(0, 4), `0+2|${memory.text(1, 0).replaceAll("\n", " ")}\n2+2|${memory.text(1, 1).replaceAll("\n", " ")}`);
  for (const [id, n] of [[1, 2], [0, 3], [0, 8], [-1, 1]]) assert.equal(memory.zoom(id, n), `No line ${id}+${n}.`);
  assert.equal(memory.date(1), `1: ${at.toString()}`);
});

test("settle waits for unsummarized view lines; the view never shows cut text", async (t) => {
  let release;
  const gate = new Promise(resolve => { release = resolve; });
  const summarize = async () => { await gate; return reply("done summary"); };
  const memory = Memory.open(await tempPath(t), { summarize, limits: { node: 64 } });
  t.after(() => memory.close());
  memory.append([{ kind: "user", text: long("pending") }]);
  assert.equal(memory.render(), `<chat>\n0+1|${PLACEHOLDER}\n</chat>`);
  let settled = false;
  const waiting = memory.settle().then(() => { settled = true; });
  await new Promise(resolve => setTimeout(resolve, 20));
  assert.equal(settled, false);
  release();
  await waiting;
  assert.equal(memory.render(), "<chat>\n0+1|done summary\n</chat>");
});

test("reopening restores the log, the tree, the view and frozen turns without new model calls", async (t) => {
  const path = await tempPath(t);
  const first = fakeCompressor();
  const memory = Memory.open(path, { summarize: first.summarize, limits: { node: 64, view: 300 } });
  memory.append(Array.from({ length: 12 }, (_, i) => ({ kind: "user", text: long(`m${i}`, 80), entry: 100 + i })), 111);
  await memory.settle();
  const parts = memory.freezeTurn(112);
  const rendered = memory.render(parts);
  memory.close();

  const second = fakeCompressor();
  const reopened = Memory.open(path, { summarize: second.summarize, limits: { node: 64, view: 300 } });
  t.after(() => reopened.close());
  await reopened.settle();
  assert.equal(second.calls.length, 0, "stored summaries are never paid for twice");
  assert.equal(reopened.count, 12);
  assert.equal(reopened.projected, 111);
  assert.equal(reopened.render(reopened.turn(112)), rendered, "a frozen turn renders byte-identically after restart");
  assert.equal(reopened.view.reduce((total, part) => total + 2 ** part.l, 0), 12);
});

test("byte cuts never split a character; tool output keeps head and tail", () => {
  assert.equal(cutBytes("aé", 2), "a");
  assert.equal(cutBytes("abc", 5), "abc");
  const capped = capText(`${"h".repeat(10)}${"m".repeat(100)}${"t".repeat(10)}`, 20);
  assert.equal(capped, `${"h".repeat(10)}\n[… 100 characters cut …]\n${"t".repeat(10)}`);
});

test("chat_search finds messages by every word, newest first, with kind/limit/before", async (t) => {
  const { summarize } = fakeCompressor();
  const memory = Memory.open(await tempPath(t), { summarize });
  t.after(() => memory.close());
  memory.append([
    { kind: "user", text: "deploy to staging" },
    { kind: "talk", text: "deploy failed, DATABASE_URL missing" },
    { kind: "echo", text: "error: DATABASE_URL is not set" },
    { kind: "tool", text: `read {"path":"src/db.ts"}` },
  ]);
  await memory.settle();
  assert.deepEqual(
    memory.search("DATABASE_URL").split("\n"),
    ["2|echo: error: DATABASE_URL is not set", "1|talk: deploy failed, DATABASE_URL missing"],
    "case-insensitive, newest first; no paging hint when every hit was returned",
  );
  assert.deepEqual(
    memory.search("deploy staging").split("\n"),
    ["0|user: deploy to staging"],
    "AND semantics across whitespace-separated words",
  );
  assert.equal(memory.search("DATABASE_URL", "echo"), "2|echo: error: DATABASE_URL is not set", "kind filter");
  assert.deepEqual(
    memory.search("DATABASE_URL", undefined, 1).split("\n"),
    ["2|echo: error: DATABASE_URL is not set", "before=2"],
    "limit caps hits and still pages",
  );
  assert.equal(memory.search("db.ts", "tool"), '3|tool: read {"path":"src/db.ts"}', "tool args are searchable");
  assert.equal(memory.search("nonexistent"), "No messages matched.");
  assert.equal(memory.search("DATABASE_URL", "nope"), "Unknown kind nope.");
});

test("zoom depth opens several levels at once", async (t) => {
  const { summarize } = fakeCompressor();
  const memory = Memory.open(await tempPath(t), { summarize });
  t.after(() => memory.close());
  memory.append([0, 1, 2, 3, 4, 5, 6, 7].map(i => ({ kind: "user", text: `line ${i}` })));
  await memory.settle();
  assert.equal(memory.zoom(0, 8, 3).split("\n").length, 8, "depth 3 opens to the messages");
  assert.equal(memory.zoom(0, 8, 2).split("\n").length, 4, "depth 2 opens to level 1");
  assert.equal(memory.zoom(0, 8, 1), memory.zoom(0, 8), "depth 1 is the old zoom");
  assert.equal(memory.zoom(0, 8, 4), "No line 0+8 at depth 4 (at most 3).", "depth beyond log2 n is refused");
});

test("chat_recall descends to the message that answers the question", async (t) => {
  const summarize = async () => reply("unused");
  const judge = async (request) => {
    const content = request.messages[0].content;
    if (request.systemPrompt.includes("single number")) {
      return reply(content.includes("5432") ? "0.97" : "0.1");
    }
    const second = content.split("Second: ")[1] ?? "";
    return reply(second.includes("5432") ? "second" : "first");
  };
  const memory = Memory.open(await tempPath(t), { summarize, judge, limits: { view: 30 } });
  t.after(() => memory.close());
  memory.append(
    [0, 1, 2, 3, 4, 5, 6, 7].map(i => ({ kind: "user", text: i === 7 ? "the staging port is 5432" : `unrelated ${i}` })),
  );
  await memory.settle();
  const result = await memory.recall("what is the staging port?");
  assert.match(result, /5432/, "recall returns the planted message text");
  assert.match(result, /message 7:/, "recall lands on the exact message");
  assert.match(result, /p=0\.97/, "the descent path records the relevance probability");
});

test("chat_recall reports none when no line reaches the minimum", async (t) => {
  const summarize = async () => reply("unused");
  const judge = async () => reply("0.05");
  const memory = Memory.open(await tempPath(t), { summarize, judge, limits: { view: 30 } });
  t.after(() => memory.close());
  memory.append([0, 1, 2, 3].map(i => ({ kind: "user", text: `note ${i}` })));
  await memory.settle();
  const result = await memory.recall("anything");
  assert.match(result, /no view line reached recall-min 0.5/);
  assert.doesNotMatch(result, /message \d:/, "no message is guessed below the threshold");
});

test("rules gate extracts a standing rule and renders it", async (t) => {
  const summarize = async () => reply("unused");
  const judge = async (request) => {
    const content = request.messages[0].content;
    const message = content.split("\nMessage: ")[1] ?? content;
    return reply(request.systemPrompt.includes("standing instruction") && message.includes("always") ? "0.9" : "0.1");
  };
  const memory = Memory.open(await tempPath(t), { summarize, judge });
  t.after(() => memory.close());
  memory.append([{ kind: "user", text: "always answer in British spelling" }]);
  await memory.settle();
  assert.ok(await memory.triageRule(0, "always answer in British spelling"), "a rule is added");
  assert.match(memory.renderRules(), /<rules>\nr1 \[0\] always answer in British spelling\n<\/rules>/);
  assert.equal(await memory.triageRule(1, "what time is it"), undefined, "a question is not a rule");
  assert.equal(memory.activeRules().length, 1);
});

test("rules triage supersedes an existing rule instead of stacking", async (t) => {
  const summarize = async () => reply("unused");
  const judge = async (request) => {
    const content = request.messages[0].content;
    const message = content.split("\nMessage: ")[1] ?? content;
    if (request.systemPrompt.includes("replaces one already listed")) {
      return reply(message.includes("American") ? "0.9 r1" : "0.1 none");
    }
    return reply("0.9");
  };
  const memory = Memory.open(await tempPath(t), { summarize, judge });
  t.after(() => memory.close());
  assert.ok(await memory.triageRule(0, "always answer in British spelling"));
  const replacement = await memory.triageRule(1, "always answer in American spelling");
  assert.ok(replacement, "the replacement is added");
  assert.equal(memory.activeRules().length, 1, "replace keeps one rule, not two");
  assert.match(memory.activeRules()[0].text, /American/);
});

test("prefetch returns a block of relevant zoomed lines", async (t) => {
  const summarize = async () => reply("unused");
  const judge = async (request) => {
    const content = request.messages[0].content;
    if (request.systemPrompt.includes("JSON object")) {
      const obj = {};
      for (const line of content.split("\n")) {
        if (!line.includes(":")) continue;
        const id = line.slice(0, line.indexOf(":")).trim();
        obj[id] = line.includes("deploy") ? 0.8 : 0.1;
      }
      return reply(JSON.stringify(obj));
    }
    return reply("0.1");
  };
  const memory = Memory.open(await tempPath(t), { summarize, judge, limits: { view: 30 } });
  t.after(() => memory.close());
  memory.append([0, 1, 2, 3].map(i => ({ kind: "user", text: i === 1 ? "deploy config" : `note ${i}` })));
  await memory.settle();
  const block = await memory.prefetch("tell me about the deploy");
  assert.ok(block, "relevant history is prefetched");
  assert.match(block, /<prefetch>/);
  assert.match(block, /deploy/);
});

test("value-score returns a fixed-vocabulary hint", async (t) => {
  const summarize = async () => reply("unused");
  const judge = async () => reply("decision high");
  const memory = Memory.open(await tempPath(t), { summarize, judge });
  t.after(() => memory.close());
  assert.equal(
    await memory.valueHint("user", "ship the onboarding fix today"),
    "This record is a decision; keep the choice and its reason. Its importance is high.",
  );
});

test("the compactor tiling coarsens under its 32K ceiling", async (t) => {
  const summarize = async () => reply("short");
  const memory = Memory.open(await tempPath(t), { summarize });
  t.after(() => memory.close());
  memory.append(Array.from({ length: 100 }, (_, i) => ({ kind: "user", text: `${i} ${"m".repeat(400)}` })));
  await memory.settle();
  await memory.idle();
  assert.ok(memory.compactViewBytes() <= 32_000, `compactor tiling stays under 32K (${memory.compactViewBytes()})`);
  assert.ok(memory.compactView.length < memory.view.length, "the compactor tiling is coarser than the main view");
});

test("merge priority measures a pair's age from its last message (the published near-tie)", () => {
  // T = 10, view 0+4, 4+4, 8+1, 9+1: first-message age picks 0–7; the spec merges 8–9.
  const view = [{ l: 2, i: 0 }, { l: 2, i: 1 }, { l: 0, i: 8 }, { l: 0, i: 9 }];
  assert.equal(mostDuePair(view, 10, () => true), 2, "8+1, 9+1 is more due than 0+4, 4+4");
  assert.equal(mostDuePair(view, 10, (l) => l !== 1), 0, "a pair whose parent is not built is skipped");
  const even = [{ l: 0, i: 0 }, { l: 0, i: 1 }, { l: 0, i: 2 }, { l: 0, i: 3 }];
  assert.equal(mostDuePair(even, 4, () => true), 0, "equal pairs go to the oldest");
});

test("the view budget counts the rendered block: labels, newlines and wrapper", async (t) => {
  const { summarize } = fakeCompressor();
  const memory = Memory.open(await tempPath(t), { summarize, limits: { node: 64, view: 400 } });
  t.after(() => memory.close());
  for (let i = 0; i < 20; i++) {
    memory.append([{ kind: "user", text: `message ${i}\r\nsecond line` }]);
    await memory.settle();
    await memory.idle();
    assert.equal(memory.viewBytes(), byteLength(memory.render()), `rendered bytes at ${i + 1} messages`);
    assert.ok(byteLength(memory.render()) <= 400, `rendered view is ${byteLength(memory.render())} bytes`);
  }
  assert.ok(memory.view.some(part => part.l > 0), "the budget forced merges");
});

test("between batches lines only append; a batch merges down to half the ceiling", async (t) => {
  const { summarize } = fakeCompressor();
  const memory = Memory.open(await tempPath(t), { summarize, limits: { node: 64, view: 1_000 } });
  t.after(() => memory.close());
  const lines = () => memory.render().split("\n").slice(1, -1);
  let previous = [];
  let batches = 0;
  let grewPastHalf = false;
  for (let i = 0; i < 120; i++) {
    memory.append([{ kind: "user", text: `message ${i}` }]);
    await memory.settle();
    await memory.idle();
    const current = lines();
    const appended = current.length === previous.length + 1 && previous.every((line, k) => line === current[k]);
    if (appended) {
      if (memory.viewBytes() > 500) grewPastHalf = true;
    } else {
      batches++;
      assert.ok(memory.viewBytes() <= 500, `a batch ends at most at half the ceiling (${memory.viewBytes()} bytes at ${i + 1})`);
    }
    previous = current;
  }
  assert.ok(batches >= 2, `the view went through repeated batches (${batches})`);
  assert.ok(grewPastHalf, "between batches the view grows past half again");
});

test("a batch that runs out of built parents stays active until it reaches its target", async (t) => {
  let release;
  const gate = new Promise(resolve => { release = resolve; });
  let n = 0;
  const summarize = async (request) => {
    await new Promise(resolve => setImmediate(resolve));
    const step = stepOf(request);
    if (!step.includes("Merge these two lines")) return reply(`summary ${n++}`.padEnd(40, "."));
    const [a, b] = step.split("\n").slice(-2);
    if (a.startsWith("merged[")) await gate; // hold every merge above level 1
    return reply(`merged[${a.slice(0, 20)}|${b.slice(0, 20)}]`);
  };
  const memory = Memory.open(await tempPath(t), { summarize, limits: { node: 64, view: 300 } });
  t.after(() => memory.close());
  memory.append(Array.from({ length: 8 }, (_, i) => ({ kind: "user", text: long(`m${i}`) })));
  await memory.settle();
  while (!memory.built(1, 3)) await new Promise(resolve => setTimeout(resolve, 5));
  assert.ok(memory.viewBytes() > 150, `level-1 merges alone cannot reach the target (${memory.viewBytes()})`);
  release();
  await memory.idle();
  assert.ok(memory.viewBytes() <= 150, `the batch resumed once parents were built (${memory.viewBytes()} bytes)`);
});

/** Leaves are 40-byte model summaries; merges of merged lines wait on `gate`. */
function gatedCompressor(gate) {
  let n = 0;
  return async (request) => {
    await new Promise(resolve => setImmediate(resolve));
    const step = stepOf(request);
    if (!step.includes("Merge these two lines")) return reply(`summary ${n++}`.padEnd(40, "."));
    const [a, b] = step.split("\n").slice(-2);
    if (a.startsWith("merged[")) await gate;
    return reply(`merged[${a.slice(0, 20)}|${b.slice(0, 20)}]`);
  };
}

test("an unfinished batch target survives reopen and resumes", async (t) => {
  const path = await tempPath(t);
  let release;
  const gate = new Promise(resolve => { release = resolve; });
  t.after(() => release());
  const memory = Memory.open(path, { summarize: gatedCompressor(gate), limits: { node: 64, view: 300 } });
  memory.append(Array.from({ length: 8 }, (_, i) => ({ kind: "user", text: long(`m${i}`) })));
  await memory.settle();
  while (!memory.built(1, 3)) await new Promise(resolve => setTimeout(resolve, 5));
  const stalled = memory.viewBytes();
  assert.ok(stalled > 150 && stalled <= 300, `the batch stalled under the ceiling, above its target (${stalled})`);
  memory.close();

  const { summarize } = fakeCompressor();
  const reopened = Memory.open(path, { summarize, limits: { node: 64, view: 300 } });
  t.after(() => reopened.close());
  await reopened.idle();
  assert.ok(reopened.viewBytes() <= 150, `the reopened batch reached its target (${reopened.viewBytes()} bytes)`);
});

test("a batch with no sibling pair left ends instead of coarsening new lines", async (t) => {
  const { summarize } = fakeCompressor();
  const memory = Memory.open(await tempPath(t), { summarize, limits: { node: 64, view: 400 } });
  t.after(() => memory.close());
  const lines = () => memory.render().split("\n").slice(1, -1);
  let previous = [];
  let before = memory.viewBytes();
  let floors = 0;
  for (let i = 0; i < 60; i++) {
    memory.append([{ kind: "user", text: `message ${i}` }]);
    await memory.settle();
    await memory.idle();
    const current = lines();
    const appended = current.length === previous.length + 1 && previous.every((line, k) => line === current[k]);
    if (!appended) {
      const grown = before + byteLength(`${i}+1|user: message ${i}\n`);
      assert.ok(grown > 400, `a merge at ${i + 1} messages without passing the ceiling (${grown} bytes)`);
      if (memory.viewBytes() > 200) floors++;
    }
    previous = current;
    before = memory.viewBytes();
  }
  assert.ok(floors > 0, "the budget is small enough to reach the structural floor");
});

test("the compactor view is re-derived from the chat view whenever the chat view merges", async (t) => {
  const { summarize } = fakeCompressor();
  const memory = Memory.open(await tempPath(t), { summarize, limits: { node: 64, view: 1_000, compact: 600 } });
  t.after(() => memory.close());
  let chat = [];
  let compact = [];
  let batches = 0;
  for (let i = 0; i < 120; i++) {
    memory.append([{ kind: "user", text: `message ${i}` }]);
    await memory.settle();
    await memory.idle();
    const chatAppended = memory.view.length === chat.length + 1
      && chat.every((part, k) => part.l === memory.view[k].l && part.i === memory.view[k].i);
    if (!chatAppended) {
      batches++;
      for (const part of memory.view) {
        assert.ok(memory.compactView.some(c => c.l >= part.l && memory.start(c) <= memory.start(part)
          && memory.start(part) < memory.start(c) + 2 ** c.l), `chat line ${memory.start(part)}+${2 ** part.l} lies inside one compactor line`);
      }
      assert.ok(memory.compactViewBytes() <= 300, `the compactor view merged to half its budget (${memory.compactViewBytes()})`);
    } else {
      const compactAppended = memory.compactView.length === compact.length + 1
        && compact.every((part, k) => part.l === memory.compactView[k].l && part.i === memory.compactView[k].i);
      assert.ok(compactAppended || memory.compactViewBytes() <= 300, `between merges the compactor view appends or batches at ${i + 1}`);
    }
    chat = memory.view.map(part => ({ ...part }));
    compact = memory.compactView.map(part => ({ ...part }));
  }
  assert.ok(batches >= 2, `the chat view merged repeatedly (${batches})`);
});
