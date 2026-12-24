// How the chat talks to its model and goes on working: retries, stand-ins,
// loop guards, making room, the advisor, handing over and the words in a
// question.
//   blood build -o agent && node --test think.test.mjs
import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { once } from "node:events";
import { dirname, join } from "node:path";
import test from "node:test";
import { lab, typing } from "./chat-bench.mjs";

const put = (root, files) => {
  for (const [name, text] of Object.entries(files)) {
    mkdirSync(dirname(join(root, name)), { recursive: true });
    writeFileSync(join(root, name), text);
  }
};
/** A lab whose config.json is `config`. */
async function set(t, config, steps) {
  const l = await lab(t, steps);
  put(l.root, { "config/config.json": JSON.stringify(config) });
  return l;
}
const read = (path) => ["read", { path }];
const content = (body) => body.messages.map((m) => String(m.content)).join("\n");

test("a failing server is asked again, as often and as long as retry says", async (t) => {
  const l = await set(t, { retry: { base_delay_ms: 1 } }, [
    { status: 500 },
    { status: 429 },
    { say: "HERE" },
  ]);
  const r = await l.pipe("a\n");
  assert.match(r.out, /trying again \(2 of 10\)[^]*HERE/);
  assert.equal(l.asked.length, 3);
  const none = await set(t, { retry: { enabled: false } }, [{ status: 500 }]);
  await none.pipe("a\n");
  assert.equal(none.asked.length, 1);
  const once_ = await set(t, { retry: { max_retries: 1, base_delay_ms: 1 } }, [
    { status: 500 },
    { status: 500 },
  ]);
  await once_.pipe("a\n");
  assert.equal(once_.asked.length, 2);
  const long = await set(t, { retry: { max_delay_ms: 1000 } }, [
    { status: 429, headers: { "retry-after": "600" } },
  ]);
  const said = await long.pipe("a\n");
  assert.match(said.out, /wait 600 s/);
  assert.equal(long.asked.length, 1);
  const short = await set(t, {}, [
    { status: 429, headers: { "retry-after-ms": "30" } },
    { say: "BACK" },
  ]);
  assert.match((await short.pipe("a\n")).out, /in 30 ms[^]*BACK/);
});

test("another model of the chain takes over, and stays while the first cools", async (t) => {
  const config = { retry: { fallback_chains: { m: ["spare"] } } };
  const l = await set(t, config, [{ status: 500 }, { say: "ONE" }, { say: "TWO" }]);
  const r = await l.pipe("a\nb\n");
  assert.match(r.out, /trying spare[^]*ONE[^]*TWO/);
  assert.deepEqual(
    l.asked.map((a) => a.body.model),
    ["m", "spare", "spare"],
  );
  const off = await set(t, { retry: { ...config.retry, model_fallback: false, max_retries: 0 } }, [
    { status: 500 },
  ]);
  await off.pipe("a\n");
  assert.equal(off.asked.length, 1);
  const limits = await set(
    t,
    { retry: { ...config.retry, fallback_on: "usage-limit", base_delay_ms: 1 } },
    [{ status: 500 }, { say: "SAME" }],
  );
  await limits.pipe("a\n");
  assert.deepEqual(
    limits.asked.map((a) => a.body.model),
    ["m", "m"],
  );
});

test("an answer that goes round is stopped and the model is redirected", async (t) => {
  const loop = "Let me check the file again. ".repeat(60);
  const l = await set(t, {}, [{ say: loop }, { say: "FINE" }]);
  const r = await l.pipe("a\n");
  assert.match(r.out, /going round in circles[^]*FINE/);
  assert.equal(l.asked.length, 2);
  assert.doesNotMatch(content(l.asked[1].body), /Let me check the file again\. Let me/);
  const thought = await set(t, {}, [{ think: loop, say: "x" }, { say: "OK" }]);
  assert.match((await thought.pipe("a\n")).out, /going round/);
  const off = await set(t, { loop_guard: { enabled: false } }, [{ say: loop }]);
  await off.pipe("a\n");
  assert.equal(off.asked.length, 1);
});

test("the same call five times in a row is pointed out", async (t) => {
  const same = { calls: [read("greet.txt")] };
  const l = await set(t, {}, [same, same, same, same, same, { say: "DONE" }]);
  await l.pipe("a\n");
  assert.doesNotMatch(content(l.asked[4].body), /same tool call/i);
  assert.match(l.asked[5].body.messages.at(-1).content, /same/i);
  const off = await set(t, { tool_loop_guard: { enabled: false } }, [
    same,
    same,
    same,
    same,
    same,
    { say: "DONE" },
  ]);
  await off.pipe("a\n");
  assert.equal(off.asked[5].body.messages.at(-1).role, "tool");
});

test("shake moves old results into files instead of asking for a summary", async (t) => {
  const l = await set(
    t,
    {
      compaction: { threshold_tokens: 50, method_order: ["shake"], keep_recent_tokens: 1 },
    },
    [{ calls: [read("big.txt")] }, { calls: [read("greet.txt")] }, { say: "DONE" }],
  );
  put(l.root, { "src/big.txt": "a line of the file\n".repeat(300) });
  const r = await l.pipe("a\n");
  assert.match(r.out, /moved old results into files/);
  assert.match(content(l.asked[2].body), /Output truncated to save room; all of it is in /);
  assert.equal(l.asked.length, 3);
});

test("an older read of a file read again is dropped, unless told not to", async (t) => {
  const steps = [{ calls: [read("big.txt")] }, { calls: [read("big.txt")] }, { say: "DONE" }];
  const big = "a line of the file\n".repeat(30);
  const l = await set(t, {}, steps);
  put(l.root, { "src/big.txt": big });
  await l.pipe("a\n");
  assert.match(content(l.asked[2].body), /Superseded by a later read/);
  const off = await set(t, { compaction: { supersede_reads: false } }, steps);
  put(off.root, { "src/big.txt": big });
  await off.pipe("a\n");
  assert.doesNotMatch(content(off.asked[2].body), /Superseded/);
});

test("the threshold, the summary length and turning it off are obeyed", async (t) => {
  const l = await set(
    t,
    { compaction: { threshold_tokens: 20, summary_max_tokens: 123, keep_recent_tokens: 1 } },
    [{ say: "x".repeat(7) }, { say: "SUM" }, { say: "TWO" }],
  );
  await l.pipe("a\nb\n");
  assert.equal(
    l.asked[1].body.max_tokens,
    123,
    JSON.stringify(l.asked.map((x) => x.body.messages.slice(1))).slice(0, 900),
  );
  assert.match(content(l.asked[2].body), /SUM/);
  const off = await set(t, { compaction: { threshold_tokens: 20, enabled: false } }, []);
  await off.pipe("a\nb\n");
  assert.equal(off.asked.length, 2);
  const per = await set(
    t,
    { compaction: { model_thresholds: { m: { tokens: 20 } }, keep_recent_tokens: 1 } },
    [{ say: "ONE" }, { say: "SUM" }, { say: "TWO" }],
  );
  await per.pipe("a\nb\n");
  assert.equal(per.asked.length, 3);
});

test("a chat that waits is summed up after a while", async (t) => {
  const l = await set(t, { compaction: { idle_threshold_tokens: 1, idle_timeout_seconds: 1 } }, [
    { say: "ONE" },
    { say: "IDLE-SUMMARY" },
  ]);
  const c = await typing(t, l, "chat", l.src, "--model", "m", "--url", l.url);
  await c.see(/›/);
  c.type("hello\r");
  await c.see(/summed up/);
  c.type("\x04");
  assert.equal(l.asked.length, 2);
});

test("sampling goes out with the request", async (t) => {
  const l = await set(
    t,
    {
      sampling: {
        temperature: 0.5,
        top_p: 0.9,
        top_k: 40,
        min_p: 0.1,
        presence_penalty: 1,
        repetition_penalty: 1.1,
      },
    },
    [],
  );
  await l.pipe("a\n");
  const b = l.asked[0].body;
  assert.deepEqual(
    [b.temperature, b.top_p, b.top_k, b.min_p, b.presence_penalty, b.repetition_penalty],
    [0.5, 0.9, 40, 0.1, 1, 1.1],
  );
  const none = await set(t, {}, []);
  await none.pipe("a\n");
  assert.equal(none.asked[0].body.temperature, undefined);
});

test("tier, verbosity and thinking budgets reach the servers that take them", async (t) => {
  const asked = [];
  const server = createServer(async (req, res) => {
    const text = (await req.setEncoding("utf8").toArray()).join("");
    if (req.method !== "GET") asked.push(JSON.parse(text));
    res.writeHead(400).end("no");
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => {
    server.closeAllConnections();
    server.close();
  });
  const url = `http://127.0.0.1:${server.address().port}/v1`;
  const l = await set(
    t,
    {
      providers: {
        openai: { url, api: "responses", key_env: "AGENT_API_KEY" },
        anthropic: { url, api: "anthropic", key_env: "AGENT_API_KEY" },
      },
      tier: { openai: "flex", anthropic: "priority" },
      chat: { thinking_budgets: { high: 3000 }, omit_thinking: true },
    },
    [],
  );
  await l.pipe("a\n", "--model", "openai/o1", "--think", "high");
  assert.equal(asked[0].service_tier, "flex");
  assert.deepEqual(asked[0].text, { verbosity: "low" });
  assert.equal(asked[0].reasoning.summary, undefined);
  await l.pipe("a\n", "--model", "anthropic/claude-3-7", "--think", "high");
  assert.equal(asked[1].speed, "fast");
  assert.equal(asked[1].thinking.budget_tokens, 3000);
  assert.equal(asked[1].thinking.display, "omitted");
});

test("the advisor reads each turn and a concern sends the agent on", async (t) => {
  const note = JSON.stringify({ notes: [{ severity: "concern", note: "CHECK-THE-TESTS" }] });
  const l = await set(t, { models: { advisor: "watcher" }, advisor: { enabled: true } }, [
    { say: "DONE" },
    { say: note },
    { say: "CHECKED" },
  ]);
  const r = await l.pipe("a\n");
  assert.equal(l.asked[1].body.model, "watcher");
  assert.match(r.out, /advisor, concern: CHECK-THE-TESTS[^]*CHECKED/);
  assert.match(content(l.asked[2].body), /<advisory advisor="advisor" severity="concern"/);
  assert.equal(l.asked.length, 3);
  const nit = await set(t, { advisor: { enabled: true, model: "watcher" } }, [
    { say: "DONE" },
    { say: note.replace("concern", "nit") },
    { say: "NEXT" },
  ]);
  await nit.pipe("a\nb\n");
  assert.match(nit.asked[2].body.messages.at(-1).content, /CHECK-THE-TESTS[^]*b$/);
});

test("a plan is asked for, and a cheaper model takes the first change", async (t) => {
  const l = await set(t, { prewalk: { enabled: true }, models: { smol: "cheap" } }, [
    { calls: [read("greet.txt")] },
    { calls: [["todo", { items: [{ text: "write x", state: "doing" }] }]] },
    { calls: [["write", { path: "x", content: "1" }]] },
    { say: "DONE" },
  ]);
  const r = await l.pipe("a\n");
  assert.deepEqual(
    l.asked.map((a) => a.body.model),
    ["m", "m", "m", "cheap"],
  );
  assert.match(content(l.asked[1].body), /write your plan as a list of steps/);
  assert.match(content(l.asked[3].body), /You now do the work that was planned/);
  assert.match(r.out, /going on with smol/);
  const word = await set(t, {}, []);
  assert.match((await word.pipe("/prewalk cheap\n/prewalk\n/prewalk off\n")).out, /takes over/);
});

test("the words of a question are read as whole words in prose", async (t) => {
  const l = await set(t, {}, []);
  await l.pipe("please ultrathink, then answer\n");
  assert.match(content(l.asked[0].body), /think hard/);
  for (const not of [
    "see `ultrathink` here",
    "the file ultrathink.md",
    "Ultrathink",
    "ultrathinking",
  ]) {
    const m = await set(t, {}, []);
    await m.pipe(`${not}\n`);
    assert.doesNotMatch(content(m.asked[0].body), /think hard/, not);
  }
  const off = await set(t, { keywords: { enabled: false } }, []);
  await off.pipe("ultrathink\n");
  assert.doesNotMatch(content(off.asked[0].body), /think hard/);
});

test("the system prompt carries the model, the tone and the tree as set", async (t) => {
  const l = await set(t, { chat: { workspace_tree: true, personality: "friendly" } }, []);
  put(l.root, { "src/sub/deep.txt": "x" });
  await l.pipe("a\n");
  const s = l.asked[0].body.messages[0].content;
  assert.match(s, /The model you are is m\./);
  assert.match(s, /warm and encouraging/);
  assert.match(s, /greet\.txt[^]*sub\/\n {2}deep\.txt/);
  const none = await set(t, { chat: { model_in_prompt: false, personality: "none" } }, []);
  await none.pipe("a\n");
  assert.doesNotMatch(none.asked[0].body.messages[0].content, /model you are|How to speak/);
});

test("task settings limit the helpers", async (t) => {
  const offered = async (task) => {
    const l = await set(t, { task }, []);
    await l.pipe("a\n", "--helpers", "3");
    return l.asked[0].body.tools.find((x) => x.function.name === "crew");
  };
  assert.equal((await offered({})).function.parameters.properties.tasks.maxItems, 3);
  assert.equal(
    (await offered({ max_concurrency: 2 })).function.parameters.properties.tasks.maxItems,
    2,
  );
  assert.equal(await offered({ max_recursion_depth: 0 }), undefined);
  assert.doesNotMatch(
    (await offered({ disabled_agents: ["scout"] })).function.description,
    /scout/,
  );
});
