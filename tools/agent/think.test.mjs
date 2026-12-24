// How the chat talks to its model and goes on working: retries, stand-ins,
// loop guards, making room, the advisor, handing over and the words in a
// question.
//   blood build -o agent && node --test think.test.mjs
import assert from "node:assert/strict";
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { once } from "node:events";
import { dirname, join } from "node:path";
import test from "node:test";
import { lab, typing } from "./chat-bench.mjs";
import { speak } from "./speakers.mjs";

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
  const l = await set(t, { retry: { baseDelayMs: 1 } }, [
    { status: 500 },
    { status: 429 },
    { say: "HERE" },
  ]);
  const r = await l.pipe("a\n");
  assert.match(r.out, /trying again \(2 of 10\)[^]*HERE/);
  // The first wait is about `baseDelayMs`, not the half second it is by itself.
  assert.match(r.out, /\(1 of 10\) in [0-9] ms/);
  assert.equal(l.asked.length, 3);
  const none = await set(t, { retry: { enabled: false } }, [{ status: 500 }]);
  await none.pipe("a\n");
  assert.equal(none.asked.length, 1);
  const once_ = await set(t, { retry: { maxRetries: 1, baseDelayMs: 1 } }, [
    { status: 500 },
    { status: 500 },
  ]);
  await once_.pipe("a\n");
  assert.equal(once_.asked.length, 2);
  const long = await set(t, { retry: { maxDelayMs: 1000 } }, [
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
  const config = { retry: { fallbackChains: { m: ["spare"] } } };
  const l = await set(t, config, [{ status: 500 }, { say: "ONE" }, { say: "TWO" }]);
  const r = await l.pipe("a\nb\n");
  assert.match(r.out, /trying spare[^]*ONE[^]*TWO/);
  assert.deepEqual(
    l.asked.map((a) => a.body.model),
    ["m", "spare", "spare"],
  );
  const off = await set(t, { retry: { ...config.retry, modelFallback: false, maxRetries: 0 } }, [
    { status: 500 },
  ]);
  await off.pipe("a\n");
  assert.equal(off.asked.length, 1);
  const limits = await set(
    t,
    { retry: { ...config.retry, fallbackOn: "usage-limit", baseDelayMs: 1 } },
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
  const l = await set(
    t,
    {
      compaction: {
        idle_threshold_tokens: 1,
        idle_timeout_seconds: 1,
        idle_method_order: ["soft"],
      },
    },
    [{ say: "ONE" }, { say: "IDLE-SUMMARY" }],
  );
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
        google: { url, api: "gemini", key_env: "AGENT_API_KEY" },
      },
      tier: { openai: "flex", anthropic: "priority", google: "priority" },
      chat: { thinking_budgets: { high: 3000, medium: 1234 }, omit_thinking: true },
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
  await l.pipe("a\n", "--model", "anthropic/claude-3-7", "--think", "medium");
  assert.equal(asked[2].thinking.budget_tokens, 1234);
  await l.pipe("a\n", "--model", "anthropic/claude-3-7", "--think", "low");
  assert.equal(asked[3].thinking.budget_tokens, 2048);
  await l.pipe("a\n", "--model", "google/gemini-3-pro");
  assert.equal(asked[4].serviceTier, "priority");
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
    { calls: [["todo", { op: "init", items: ["write x"] }]] },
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

/** How many requests two questions cost, one answer each: 3 if it summed up. */
async function cost(t, config, ...more) {
  const l = await set(t, config, [{ say: "ONE" }, { say: "SUM" }, { say: "TWO" }]);
  await l.pipe("a\nb\n", ...more);
  return l.asked.length;
}

test("a threshold can be a share, or what the window leaves beside a reserve", async (t) => {
  const keep = { keep_recent_tokens: 1 };
  assert.equal(await cost(t, { context: 1000, compaction: { threshold_percent: 1, ...keep } }), 3);
  assert.equal(
    await cost(t, { context: 100000, compaction: { threshold_percent: 1, ...keep } }),
    2,
  );
  const small = { models: { s: { model: "m", context: 200 } } };
  assert.equal(await cost(t, { ...small, compaction: keep }, "--model", "s"), 3);
  assert.equal(
    await cost(t, { ...small, compaction: { ...keep, reserve_tokens: 10 } }, "--model", "s"),
    2,
  );
  const per = { model_thresholds: { m: { tokens: 20 } }, model_thresholds_enabled: false, ...keep };
  assert.equal(await cost(t, { compaction: per }), 2);
});

test("it sums up between the steps of one question, unless told not to", async (t) => {
  const steps = [{ calls: [read("greet.txt")] }, { say: "SUM" }, { say: "DONE" }];
  const compaction = { threshold_tokens: 20, keep_recent_tokens: 1 };
  const l = await set(t, { compaction }, steps);
  await l.pipe("a\n");
  assert.equal(l.asked.length, 3);
  const off = await set(t, { compaction: { ...compaction, mid_turn: false } }, steps);
  await off.pipe("a\n");
  assert.equal(off.asked.length, 2);
});

test("a search that found nothing is dropped once it was seen", async (t) => {
  const steps = [
    { calls: [["glob", { pattern: "*.nothing" }]] },
    { calls: [read("greet.txt")] },
    { say: "DONE" },
  ];
  const l = await set(t, {}, steps);
  await l.pipe("a\n");
  assert.match(
    content(l.asked[2].body),
    /Uneventful result elided/,
    JSON.stringify(l.asked[2].body.messages.slice(1)),
  );
  const off = await set(t, { compaction: { drop_useless: false } }, steps);
  await off.pipe("a\n");
  assert.doesNotMatch(content(off.asked[2].body), /Uneventful/);
});

test("the loop guards can be narrowed", async (t) => {
  const loop = "Let me check the file again. ".repeat(60);
  const answers = await set(t, { loop_guard: { check_answers: false } }, [{ say: loop }]);
  await answers.pipe("a\n");
  assert.equal(answers.asked.length, 1);
  const same = { calls: [read("greet.txt")] };
  const two = await set(t, { tool_loop_guard: { threshold: 2 } }, [same, same, { say: "DONE" }]);
  await two.pipe("a\n");
  assert.equal(two.asked[2].body.messages.at(-1).role, "user");
  const free = await set(t, { tool_loop_guard: { threshold: 2, exempt: ["read"] } }, [
    same,
    same,
    { say: "DONE" },
  ]);
  await free.pipe("a\n");
  assert.equal(free.asked[2].body.messages.at(-1).role, "tool");
});

const notes = (...list) =>
  JSON.stringify({ notes: list.map(([severity, note]) => ({ severity, note })) });
const advisor = (more) => ({ advisor: { enabled: true, model: "watcher", ...more } });
const models = (l) => l.asked.map((a) => a.body.model);

test("the advisor reviews as often as told", async (t) => {
  const steps = [{ calls: [read("greet.txt")] }];
  const none = { say: notes() };
  const every = await set(t, advisor({}), [...steps, none, { say: "DONE" }, none]);
  await every.pipe("a\n");
  assert.deepEqual(models(every), ["m", "watcher", "m", "watcher"]);
  for (const how of [{ review_mode: "agent-end" }, { review_interval: 2 }]) {
    const l = await set(t, advisor(how), [...steps, { say: "DONE" }, none]);
    await l.pipe("a\n");
    assert.deepEqual(models(l), ["m", "m", "watcher"], JSON.stringify(how));
  }
});

test("the advisor's notes are limited, and only weighty enough ones wake", async (t) => {
  const two = { say: notes(["concern", "FIRST"], ["concern", "SECOND"]) };
  const most = await set(t, advisor({ max_notes_per_update: 1 }), [
    { say: "DONE" },
    two,
    { say: "OK" },
  ]);
  const r = await most.pipe("a\n");
  assert.match(r.out, /FIRST/);
  assert.doesNotMatch(r.out, /SECOND/);
  const blockers = await set(t, advisor({ continue_severity: "blocker" }), [{ say: "DONE" }, two]);
  await blockers.pipe("a\n");
  assert.equal(blockers.asked.length, 2);
});

test("thoughts can be shown, and skills left out", async (t) => {
  const shown = await set(t, {}, [{ think: "PONDERING", say: "x" }]);
  assert.match((await shown.pipe("a\n")).out, /PONDERING/);
  const hidden = await set(t, { chat: { hide_thinking: true } }, [
    { think: "PONDERING", say: "x" },
  ]);
  assert.doesNotMatch((await hidden.pipe("a\n")).out, /PONDERING/);
  const skill = { "config/skills/tidy/SKILL.md": "---\ndescription: TIDY-UP\n---\nx" };
  for (const [skillful, there] of [
    [true, true],
    [false, false],
  ]) {
    const l = await set(t, { chat: { skillful } }, []);
    put(l.root, skill);
    await l.pipe("a\n");
    assert.equal(l.asked[0].body.messages[0].content.includes("TIDY-UP"), there);
  }
});

test("each word asks for its own thing, and each can be turned off", async (t) => {
  const asks = async (word, keywords, ...more) => {
    const l = await set(t, { keywords }, []);
    await l.pipe(`${word} please\n`, ...more);
    return l.asked[0].body.messages.at(-1).content;
  };
  for (const [word, key, note] of [
    ["chillax", "chillax", /think briefly/],
    ["orchestrate", "orchestrate", /Split this up/],
    ["workflowz", "workflow", /set workflow/],
    ["jevify", "jevify", /Judge in bulk/],
  ]) {
    assert.match(await asks(word, {}, "--helpers", "2"), note, word);
    assert.doesNotMatch(await asks(word, { [key]: false }, "--helpers", "2"), note, word);
  }
  assert.doesNotMatch(await asks("orchestrate", {}), /Split this up/);
});

test("a helper takes the model set for its kind and is told when its budget ends", async (t) => {
  const l = await set(
    t,
    { task: { agent_model_overrides: { task: "cheap" }, soft_request_budget: 1 } },
    [
      { calls: [["crew", { action: "start", tasks: [{ what: "look" }] }]] },
      { calls: [read("greet.txt")] },
      { say: "FOUND" },
      { say: "DONE" },
    ],
  );
  await l.pipe("a\n", "--helpers", "1");
  assert.deepEqual(models(l), ["m", "cheap", "cheap", "m"]);
  assert.match(content(l.asked[2].body), /budget of 1 requests/);
});

test("todo, plans, goals and stream rules can be turned off, or planning be first", async (t) => {
  const names = async (config) => {
    const l = await set(t, config, []);
    await l.pipe("a\n");
    return l.asked[0].body.tools.map((x) => x.function.name);
  };
  assert.ok((await names({})).includes("todo"));
  const without = await names({ todo: { enabled: false } });
  assert.ok(!without.includes("todo") && without.includes("read"));
  const off = await set(t, { plan: { enabled: false }, goal: { enabled: false } }, []);
  const r = await off.pipe("/plan add a file\n/goal be done\n");
  assert.match(r.out, /plan\.enabled[^]*goal\.enabled/);
  assert.equal(off.asked.length, 0);
  const first = await set(t, { plan: { default_on_startup: true } }, []);
  await first.pipe("a\n");
  assert.match(first.asked[0].body.messages.at(-1).content, /plan/i);
  const rules = { "src/.agent/config.json": '{"watch":[{"when":"FORBIDDEN","say":"STOP-IT"}]}' };
  for (const [enabled, times] of [
    [true, 2],
    [false, 1],
  ]) {
    const l = await set(t, { ttsr: { enabled } }, [{ say: "FORBIDDEN\n" }]);
    put(l.root, rules);
    await l.pipe("a\n");
    assert.equal(l.asked.length, times);
  }
});

test("an OpenRouter route is named beside the model", async (t) => {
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
  const providers = { openrouter: { url, key_env: "AGENT_API_KEY" } };
  const l = await set(t, { providers: { ...providers, openrouterVariant: "nitro" } }, []);
  await l.pipe("a\n", "--model", "openrouter/x/y");
  assert.equal(asked[0].model, "x/y:nitro");
});

/**
 * A server that keeps what was before each thought it signs, as the real ones
 * do, and notes every thought that comes back after something else.
 */
async function signing(t, api, config, steps) {
  const made = new Map();
  const bad = [];
  const asked = [];
  const same = (x) => JSON.stringify(x, (key, v) => (key === "cache_control" ? undefined : v));
  const thought = (p) => ["thinking", "redacted_thinking", "reasoning"].includes(p.type);
  const signature = (p) => p.signature ?? p.encrypted_content;
  /** The system prompt, tools and messages without thoughts; the thoughts and where they were. */
  const parted = (body) => {
    const thoughts = [];
    const messages = [];
    for (const m of body.contents ?? []) {
      const parts = m.parts.map(({ thoughtSignature, ...p }) => {
        if (thoughtSignature) thoughts.push([thoughtSignature, messages.length]);
        return p;
      });
      messages.push({ ...m, parts });
    }
    for (const m of (api === "anthropic" ? body.messages : body.input) ?? []) {
      if (thought(m)) {
        thoughts.push([signature(m), messages.length]);
        continue;
      }
      if (api !== "anthropic") {
        const { id, ...rest } = m;
        messages.push(rest);
        continue;
      }
      for (const p of m.content) if (thought(p)) thoughts.push([signature(p), messages.length]);
      messages.push({ ...m, content: m.content.filter((p) => !thought(p)) });
    }
    const system = body.system ?? body.instructions ?? body.systemInstruction;
    return { head: same([system, body.tools]), messages, thoughts };
  };
  const server = createServer(async (req, res) => {
    const text = (await req.setEncoding("utf8").toArray()).join("");
    if (req.method === "GET" || /count/u.test(req.url)) return res.end('{"data":[]}');
    const body = JSON.parse(text);
    asked.push(body);
    const now = parted(body);
    // A request without tools is aside from the talk: it keeps nothing.
    if (body.tools) {
      let last = null;
      for (const [sig, at] of now.thoughts) {
        const was = made.get(sig);
        if (was.head !== now.head) bad.push([asked.length, sig, "system or tools"]);
        else if (was.messages !== same(now.messages.slice(0, at)))
          bad.push([asked.length, sig, "an earlier message"]);
        else if (last && was.after !== last) bad.push([asked.length, sig, "one left out before"]);
        last = sig;
      }
    }
    const step = steps[asked.length - 1] ?? { say: "ok" };
    if (step.status) return res.writeHead(step.status).end("rate limit");
    const out = speak[api](step, asked.length, body.stream || req.url.includes("stream"));
    for (const m of out.matchAll(/"(?:signature|encrypted_content|thoughtSignature)":"([^"]+)"/gu))
      made.set(m[1], {
        head: now.head,
        messages: same(now.messages),
        after: now.thoughts.at(-1)?.[0],
      });
    res.end(out);
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => {
    server.closeAllConnections();
    server.close();
  });
  const url = `http://127.0.0.1:${server.address().port}/v1`;
  const l = await set(
    t,
    { providers: { it: { url, api, key_env: "AGENT_API_KEY" } }, ...config },
    [],
  );
  const model = {
    anthropic: "it/claude-opus-5-6",
    responses: "it/gpt-6.2",
    gemini: "it/gemini-3-pro",
  }[api];
  return {
    ...l,
    asked,
    bad,
    held: () => parted(asked.at(-1)).thoughts.length,
    run: (input, ...more) => l.pipe(input, "--model", model, ...more),
  };
}

const step = (k, more) => ({ think: `thought ${k}`, ...more });
const big = "a line of the file\n".repeat(200);

for (const api of ["anthropic", "responses"]) {
  test(`${api}: changed instructions and words leave the thoughts standing`, async (t) => {
    const l = await signing(t, api, {}, [
      step(1, { calls: [read("greet.txt")] }),
      step(2, { say: "A" }),
      step(3, { say: "B" }),
      step(4, { say: "C" }),
      step(5, { say: "D" }),
    ]);
    put(l.root, { "src/AGENTS.md": "OLD-RULE" });
    await l.run("a\n/plan look\nultrathink orchestrate\n", "--helpers", "2");
    put(l.root, { "src/AGENTS.md": "NEW-RULE" });
    const r = await l.run("e\n", "--resume", "last", "--helpers", "2");
    assert.equal(r.code, 0, r.err);
    assert.deepEqual(l.bad, []);
    assert.equal(l.held(), 4, "the earlier thoughts are still sent");
    assert.match(JSON.stringify(l.asked.at(-1)), /instructions have changed[^]*NEW-RULE/);
  });

  test(`${api}: what makes room takes the thoughts after it, not the words`, async (t) => {
    for (const compaction of [
      { threshold_tokens: 20, method_order: ["shake"], keep_recent_tokens: 1 },
      { threshold_tokens: 20, method_order: ["soft"], keep_recent_tokens: 300 },
    ]) {
      const l = await signing(t, api, { compaction }, [
        step(1, { calls: [read("big.txt")] }),
        step(2, { calls: [read("greet.txt")] }),
        step(3, { say: "KEPT-WORDS" }),
        step(4, { say: "SUMMARY" }),
        step(5, { say: "B" }),
        step(6, { say: "C" }),
      ]);
      put(l.root, { "src/big.txt": big });
      const r = await l.run("a\nb\nc\n");
      assert.equal(r.code, 0, r.err);
      assert.deepEqual(l.bad, [], JSON.stringify(compaction));
    }
  });

  test(`${api}: a new tool gives up the thoughts so far and keeps the talk`, async (t) => {
    const l = await signing(t, api, {}, [step(1, { say: "A" }), step(2, { say: "B" })]);
    await l.run("a\n");
    await l.run("b\n", "--resume", "last", "--helpers", "2");
    assert.deepEqual(l.bad, []);
    assert.equal(l.held(), 0);
    assert.match(JSON.stringify(l.asked.at(-1).tools), /"crew"/);
    assert.match(JSON.stringify(l.asked.at(-1)), /"A"/);
  });
}

test("a rate limit does not take signed thoughts to another model, unless told", async (t) => {
  const retry = {
    baseDelayMs: 1,
    fallbackChains: { "it/claude-opus-5-6": ["it/claude-sonnet-5-6"] },
  };
  const steps = [step(1, { say: "A" }), { status: 429, say: "" }, step(3, { say: "B" })];
  for (const [walks, second] of [
    [false, "claude-opus-5-6"],
    [true, "claude-sonnet-5-6"],
  ]) {
    const l = await signing(
      t,
      "anthropic",
      { retry: { ...retry, rateLimitWalksChain: walks } },
      steps,
    );
    await l.run("a\nb\n");
    assert.equal(l.asked[2].model, second, `walks: ${walks}`);
  }
});

test("a stream that stays silent is given up and asked again", async (t) => {
  for (const [name, begin] of [
    ["streamFirstEventTimeoutSeconds", false],
    ["streamIdleTimeoutSeconds", true],
  ]) {
    let asked = 0;
    const server = createServer(async (req, res) => {
      await req.toArray();
      if (req.method === "GET") return res.end('{"data":[]}');
      res.writeHead(200, { "content-type": "text/event-stream" });
      if ((asked += 1) === 1) {
        if (begin) res.write('data: {"choices":[{"index":0,"delta":{"role":"assistant"}}]}\n\n');
        else res.write(": waiting\n\n");
        const beat = begin ? null : setInterval(() => res.write(": waiting\n\n"), 200);
        res.on("close", () => clearInterval(beat));
        return;
      }
      res.end('data: {"choices":[{"index":0,"delta":{"content":"LATER"}}]}\n\ndata: [DONE]\n\n');
    }).listen(0, "127.0.0.1");
    await once(server, "listening");
    t.after(() => {
      server.closeAllConnections();
      server.close();
    });
    const url = `http://127.0.0.1:${server.address().port}/v1`;
    const config = { providers: { it: { url, key_env: "AGENT_API_KEY" } } };
    const providers = { ...config.providers, [name]: 1 };
    const l = await set(t, { providers, retry: { baseDelayMs: 1 } }, []);
    const out = await l.pipe("a\n", "--model", "it/m");
    assert.match(out.out, /LATER/, `${name}: ${out.err}`);
    assert.equal(asked, 2, name);
  }
});

test("headings of a plan without a call are stopped, for Gemini", async (t) => {
  const heads = Array.from({ length: 9 }, (_, k) => `**Plan part ${k}**\nthinking it over\n`).join(
    "",
  );
  for (const [tool_call_reminder, times] of [
    [true, 2],
    [false, 1],
  ]) {
    const l = await signing(t, "gemini", { loop_guard: { tool_call_reminder } }, [
      { think: heads },
    ]);
    const r = await l.run("a\n");
    assert.equal(l.asked.length, times, r.out + r.err);
  }
});

test("after an interruption the advisor's concerns wait for some turns", async (t) => {
  const concern = (n) => ({ say: notes(["concern", `NOTE-${n}`]) });
  for (const [immune_turns, times] of [
    [3, 4],
    [0, 5],
  ]) {
    const l = await set(t, advisor({ immune_turns, continue_severity: "concern" }), [
      { calls: [read("greet.txt")] },
      { say: notes(["blocker", "STOP"]) },
      { say: "DONE" },
      concern(1),
      { say: "AGAIN" },
      { say: notes() },
    ]);
    await l.pipe("a\n");
    assert.equal(l.asked.length, times, `immune ${immune_turns}`);
  }
});

test("a model that outgrows its room moves to the larger one named for it", async (t) => {
  const config = {
    models: { s: { model: "m", context: 200, promote: "big" }, big: "m-large" },
    compaction: { threshold_tokens: 20, context_promotion: true },
  };
  const l = await set(t, config, [{ say: "ONE" }, { say: "TWO" }]);
  const r = await l.pipe("a\nb\n", "--model", "s");
  assert.match(r.out, /outgrew the model/);
  assert.equal(l.asked[1].body.model, "m-large");
  assert.equal(l.asked.length, 2);
});

test("messages sent while it works go in one at a time, or all", async (t) => {
  for (const [steering_mode, expected] of [
    ["one-at-a-time", [1, 1]],
    ["all", [2, 0]],
  ]) {
    let l = null;
    const post = () => {
      const desk = join(l.root, "state", l.state()[0]);
      writeFileSync(join(desk, "mail-1"), "STEER-1");
      writeFileSync(join(desk, "mail-2"), "STEER-2");
    };
    l = await set(t, { chat: { steering_mode } }, [
      { calls: [read("greet.txt")], meanwhile: post },
      { calls: [read("greet.txt")] },
      { say: "DONE" },
    ]);
    await l.pipe("a\n");
    const count = (k) =>
      l.asked[k].body.messages.filter((m) => String(m.content).startsWith("STEER")).length;
    assert.deepEqual([count(1), count(2) - count(1)], expected, steering_mode);
  }
});

test("a helper is stopped when its time is up", async (t) => {
  const l = await set(t, { task: { max_runtime_ms: 1000 } }, [
    { calls: [["crew", { action: "start", tasks: [{ what: "look" }] }]] },
    { calls: [["bash", { command: "sleep 2" }]] },
    { say: "DONE" },
  ]);
  await l.pipe("a\n", "--helpers", "1", "--approve", "never");
  assert.equal(l.asked.length, 3, JSON.stringify(l.asked.map((a) => a.body.messages)).slice(-3000));
  assert.match(
    String(l.asked[2].body.messages.at(-1).content),
    /time/i,
    JSON.stringify(l.asked.map((a) => a.body.messages.slice(1))),
  );
});

test("a handoff is kept on disk when asked, and a summary can come from a server of one's own", async (t) => {
  const sent = [];
  const server = createServer(async (req, res) => {
    sent.push(JSON.parse((await req.setEncoding("utf8").toArray()).join("")));
    res.end('{"summary":"FAR-SUMMARY"}');
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => server.close());
  const compaction = {
    threshold_tokens: 20,
    keep_recent_tokens: 1,
    method_order: ["remote"],
    remote_endpoint: `http://127.0.0.1:${server.address().port}/compact`,
  };
  const far = await set(t, { compaction }, [{ say: "ONE" }, { say: "TWO" }]);
  await far.pipe("a\nb\n");
  assert.equal(sent.length, 1);
  assert.match(sent[0].prompt, /ONE/);
  assert.match(content(far.asked.at(-1).body), /FAR-SUMMARY/);

  const kept = await set(
    t,
    {
      compaction: {
        threshold_tokens: 20,
        keep_recent_tokens: 1,
        method_order: ["handoff"],
        handoff_save_to_disk: true,
      },
    },
    [{ say: "ONE" }, { say: "HANDOFF" }, { say: "TWO" }],
  );
  await kept.pipe("a\nb\n");
  const desk = join(kept.root, "state", kept.state()[0]);
  const [file] = readdirSync(desk).filter((n) => n.startsWith("handoff-"));
  assert.equal(readFileSync(join(desk, file), "utf8"), "HANDOFF");
});

test("a usage limit the server times is waited out, only when asked", async (t) => {
  const limit = { status: 429, body: "usage limit", headers: { "retry-after-ms": "30" } };
  for (const [waitForUsageReset, times] of [
    [true, 2],
    [false, 1],
  ]) {
    const retry = { maxDelayMs: 5, modelFallback: false, waitForUsageReset };
    const l = await set(t, { retry }, [limit, { say: "LATER" }]);
    await l.pipe("a\n");
    assert.equal(l.asked.length, times);
  }
});

test("with revert never, the model that stood in stays", async (t) => {
  const retry = { fallbackChains: { m: ["spare"] }, fallbackRevertPolicy: "never" };
  const l = await set(t, { retry }, [{ status: 500 }, { say: "ONE" }, { say: "TWO" }]);
  await l.pipe("a\n");
  await l.pipe("b\n", "--resume", "last");
  assert.equal(l.asked.at(-1).body.model, "spare");
});

test("a helper's budget can be set by kind, and ends without notice if told so", async (t) => {
  const l = await set(
    t,
    { task: { agent_soft_request_budget: { task: 1 }, soft_request_budget_notice: false } },
    [
      { calls: [["crew", { action: "start", tasks: [{ what: "look" }] }]] },
      { calls: [read("greet.txt")] },
      { calls: [read("greet.txt")] },
      { say: "DONE" },
    ],
  );
  await l.pipe("a\n", "--helpers", "1");
  assert.ok(!JSON.stringify(l.asked.map((a) => a.body)).includes("budget of 1"));
  assert.match(content(l.asked.at(-1).body), /soft_request_budget/);
});

test("gemini: the instructions of the beginning stay while its calls are signed", async (t) => {
  const l = await signing(t, "gemini", {}, [{ calls: [read("greet.txt")] }, { say: "A" }]);
  put(l.root, { "src/AGENTS.md": "OLD-RULE" });
  await l.run("a\n");
  put(l.root, { "src/AGENTS.md": "NEW-RULE" });
  await l.run("b\n", "--resume", "last");
  assert.deepEqual(l.bad, []);
  assert.equal(l.held(), 1);
  assert.match(JSON.stringify(l.asked.at(-1).contents), /instructions have changed[^]*NEW-RULE/);
});

const rewriting = `let n = 0;
export default (pi) => {
  pi.on("context", (e) => {
    n += 1;
    const messages = [...e.messages];
    if (n === 3) messages[1] = { ...messages[1], content: [{ type: "text", text: "REWRITTEN" }] };
    return { messages };
  });
};`;
const retelling = `let n = 0;
export default (pi) => {
  pi.on("before_agent_start", (e) => ({ systemPrompt: e.systemPrompt + " TURN-" + (n += 1) }));
};`;
const SERVER = `require("readline").createInterface({input:process.stdin}).on("line",l=>{const q=JSON.parse(l);if(q.id===undefined)return;const r=q.method==="tools/list"?{tools:[{name:"hi",inputSchema:{type:"object"}}]}:{protocolVersion:"2025-06-18",capabilities:{},serverInfo:{name:"s",version:"1"}};console.log(JSON.stringify({jsonrpc:"2.0",id:q.id,result:r}))})`;

for (const api of ["anthropic", "responses"]) {
  const said = (n) => Array.from({ length: n }, (_, k) => step(k + 1, { say: `S${k}` }));

  test(`${api}: a module that rewrites what is sent, or the instructions, costs no refusal`, async (t) => {
    const l = await signing(t, api, {}, said(5));
    put(l.root, { "rewrite.mjs": rewriting });
    await l.run("a\nb\nc\nd\ne\n", "-e", join(l.root, "rewrite.mjs"));
    assert.deepEqual(l.bad, []);
    assert.match(JSON.stringify(l.asked[2]), /REWRITTEN/);
    assert.ok(l.held() > 0, "thoughts made after the rewriting stand");

    const told = await signing(t, api, {}, said(3));
    put(told.root, { "retell.mjs": retelling });
    await told.run("a\nb\nc\n", "-e", join(told.root, "retell.mjs"));
    assert.deepEqual(told.bad, []);
    assert.equal(told.held(), 2);
    assert.match(JSON.stringify(told.asked.at(-1)), /TURN-3/);
  });

  test(`${api}: a server of tools that goes away leaves the thoughts standing`, async (t) => {
    const l = await signing(t, api, {}, [step(1, { say: "A" }), step(2, { say: "B" })]);
    const list = join(l.env.AGENT_CONFIG, "mcp.json");
    put(l.env.AGENT_CONFIG, {
      "mcp.json": JSON.stringify({
        mcpServers: { near: { command: process.execPath, args: ["-e", SERVER] } },
      }),
    });
    await l.run("a\n");
    assert.match(JSON.stringify(l.asked[0].tools), /near__hi/);
    writeFileSync(list, '{"mcpServers":{}}');
    await l.run("b\n", "--resume", "last");
    assert.deepEqual(l.bad, []);
    assert.equal(l.held(), 1);
  });

  test(`${api}: plan mode and a handoff to a cheaper model leave the thoughts standing`, async (t) => {
    const l = await signing(t, api, { prewalk: { enabled: true, into: "it/cheap" } }, [
      step(1, { say: "PLANNED" }),
      step(2, {
        calls: [
          ["todo", { items: [{ text: "write x", state: "doing" }] }],
          ["write", { path: "new.txt", content: "x" }],
        ],
      }),
      step(3, { say: "B" }),
      step(4, { say: "C" }),
    ]);
    const ran = await l.run("/plan look\n/go\nmore\n", "--approve", "never");
    assert.deepEqual(l.bad, []);
    assert.ok(l.held() > 0);
    assert.equal(l.asked.at(-1).model, "cheap", ran.out);
  });
}

/** A maker's server that sums up: Claude by a block, OpenAI by its own address. */
async function summing(t, api, steps) {
  const asked = [];
  const server = createServer(async (req, res) => {
    const text = (await req.setEncoding("utf8").toArray()).join("");
    const body = text ? JSON.parse(text) : null;
    if (req.method === "GET") return res.end('{"data":[]}');
    asked.push({ url: req.url, beta: req.headers["anthropic-beta"] ?? "", body });
    if (req.url.endsWith("/responses/compact"))
      return res.end(
        JSON.stringify({ output: [{ type: "compaction", encrypted_content: "SEALED-OPENAI" }] }),
      );
    if (body.compaction)
      return res.end(
        JSON.stringify({
          content: [{ type: "compaction", content: "SEALED-CLAUDE", signature: "sig" }],
          stop_reason: "compaction",
        }),
      );
    res.end(speak[api](steps[asked.length - 1] ?? { say: "ok" }, asked.length, body.stream));
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => {
    server.closeAllConnections();
    server.close();
  });
  const url = `http://127.0.0.1:${server.address().port}/v1`;
  const provider = { url, api, key_env: "AGENT_API_KEY", remote_compaction: true };
  const config = {
    providers: { it: provider },
    compaction: { threshold_tokens: 20, keep_recent_tokens: 1 },
  };
  const l = await set(t, config, []);
  const model = api === "anthropic" ? "it/claude-opus-5-6" : "it/gpt-6.2";
  return { ...l, asked, run: (input) => l.pipe(input, "--model", model) };
}

test("Claude and OpenAI sum up a talk themselves, and what they sealed is sent back", async (t) => {
  for (const [api, seal] of [
    ["anthropic", "SEALED-CLAUDE"],
    ["responses", "SEALED-OPENAI"],
  ]) {
    const l = await summing(t, api, [{ say: "ONE" }, { say: "unused" }, { say: "TWO" }]);
    const r = await l.run("a\nb\n");
    assert.equal(r.code, 0, r.err);
    assert.equal(l.asked.length, 3, r.out);
    if (api === "anthropic") {
      assert.deepEqual(l.asked[1].body.compaction, { type: "summarize" });
      assert.match(l.asked[2].beta, /compact-2026-09-04/);
      const [block] = l.asked[2].body.messages[0].content;
      assert.deepEqual(block, { type: "compaction", content: seal, signature: "sig" });
    } else {
      assert.match(l.asked[1].url, /responses\/compact$/);
      assert.equal(l.asked[2].body.input[0].encrypted_content, seal);
    }
    assert.doesNotMatch(JSON.stringify(l.asked[2].body), /"ONE"/);
  }
});

test("a watch rule speaks once, again after a gap, or only after the answer, as told", async (t) => {
  const rules = { "src/.agent/config.json": '{"watch":[{"when":"FORBIDDEN","say":"STOP-IT"}]}' };
  const bad = { say: "a FORBIDDEN word" };
  const asked = async (ttsr) => {
    const l = await set(t, { ttsr }, [bad, { say: "fine" }, bad, { say: "fine" }]);
    put(l.root, rules);
    await l.pipe("a\nb\n");
    return l.asked.map((a) => content(a.body));
  };
  const once = await asked({});
  assert.equal(once.length, 3);
  assert.match(once[1], /\[stopped\][^]*STOP-IT/);
  assert.doesNotMatch(once[1], /a FORBIDDEN word/);
  assert.match((await asked({ context_mode: "keep" }))[1], /a FORBIDDEN word[^]*STOP-IT/);
  assert.equal((await asked({ repeat_mode: "after-gap", repeat_gap: 1 })).length, 4);
  assert.match(
    (await asked({ interrupt_mode: "never" }))[1],
    /a FORBIDDEN word[^]*was broken: STOP-IT/,
  );
  assert.equal((await asked({ disabled_rules: ["FORBIDDEN"] })).length, 2);
});

test("task settings shape how work is given out", async (t) => {
  const give = (more) => ["crew", { action: "start", tasks: [{ what: "look", ...more }] }];
  const config = {
    task: { batch: false, enable_effort: true, max_effort: "medium", eager: "always" },
  };
  const l = await set(t, config, [{ calls: [give({ effort: "hi" })] }, { say: "FOUND" }]);
  await l.pipe("a\n", "--helpers", "3");
  const crew = l.asked[0].body.tools.find((x) => x.function.name === "crew").function;
  assert.equal(crew.parameters.properties.tasks.maxItems, 1);
  assert.match(crew.description, /every task of any size/);
  assert.equal(l.asked[1].body.reasoning_effort, "medium");
  const held = await set(t, { task: { isolation_apply: false } }, [
    { calls: [give({ write: true })] },
    { calls: [["write", { path: "made.txt", content: "x" }]] },
    { say: "WROTE" },
  ]);
  await held.pipe("a\n", "--helpers", "1", "--approve", "never");
  assert.ok(!existsSync(join(held.src, "made.txt")));
});

test("omp's costlier choices are taken with one setting", async (t) => {
  for (const [config, high] of [
    [{}, false],
    [{ defaults: { set: "omp" } }, true],
  ]) {
    const l = await set(t, config, []);
    await l.pipe("a\n");
    assert.equal(l.asked[0].body.reasoning_effort === "high", high);
  }
});
