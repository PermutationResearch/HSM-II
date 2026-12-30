// How the chat talks to its model and goes on working: retries, stand-ins,
// loop guards, making room, the advisor, handing over and the words in a
// question.
//   blood build -o agent && node --test think.test.mjs
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { once } from "node:events";
import zlib from "node:zlib";
import { basename, dirname, join } from "node:path";
import test from "node:test";
import { lab, typing } from "./chat-bench.mjs";
import { createHash } from "node:crypto";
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

test("model overrides merge nested options, drop fields and respect a changed alias", async (t) => {
  const l = await set(
    t,
    {
      models: {
        m: {
          model: "backend",
          request: {
            stream_options: { extra: true },
            metadata: { route: "small" },
            temperature: 0.25,
            tools: null,
          },
        },
      },
    },
    [{ say: "one" }, { say: "two" }],
  );
  await l.pipe("first\n");
  put(l.root, {
    "config/config.json": JSON.stringify({
      models: { m: { model: "next", request: { temperature: 0.7 } } },
    }),
  });
  await l.pipe("second\n");
  const [first, second] = l.asked.map((x) => x.body);
  assert.equal(first.model, "backend");
  assert.deepEqual(first.stream_options, { include_usage: true, extra: true });
  assert.equal(first.temperature, 0.25);
  assert.equal(first.metadata.route, "small");
  assert.equal(first.tools, undefined);
  assert.equal(second.model, "next");
  assert.equal(second.temperature, 0.7);
  assert.equal(second.metadata, undefined);
  assert.ok(second.tools.length > 0);
});

test("a pause after the first word does not time out or repeat the request", async (t) => {
  const l = await set(t, { retry: { first_event_seconds: 1, base_delay_ms: 1 } }, [
    { say: "one", later: [" two"], wait: 1400 },
  ]);
  const r = await l.pipe("hello\n");
  assert.equal(l.asked.length, 1, r.out);
  assert.match(r.out, /one two/);
});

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

test("extendedContext takes the long window where it costs more, and only then", async (t) => {
  for (const [extended, model, room] of [
    [false, "gpt-5.4", 231_200],
    [true, "gpt-5.4", 892_500],
    [false, "claude-haiku-5-5", 83_616],
    [false, "gpt-5.4-mini", 100_000],
  ]) {
    const l = await lab(t, []);
    put(l.root, { "config/config.json": JSON.stringify({ extendedContext: extended }) });
    const r = await l.pipe("/room\n", "--model", model);
    assert.match(r.out, new RegExp(`summed up beyond ${room} tokens`), r.out);
  }
  const l = await lab(t, []);
  const r = await l.pipe("/extended-context on\n/extended-context off\n", "--model", "gpt-5.4");
  assert.match(r.out, /beyond 892500 [^]*beyond 231200 /);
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
  // omp's `off` is our `none`.
  await l.pipe("a\n", "--model", "openai/o1", "--think", "off");
  assert.equal(asked[5].reasoning.effort, "none");
  // And `persistent`, which only some Codex models take, is not sent.
  await l.pipe("a\n", "--model", "openai/o1", "--think", "persistent");
  assert.equal(asked[6].reasoning.effort, "high");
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

test("a helper's time is 30 minutes unset, and without limit at omp's 0", async (t) => {
  for (const [task, seconds] of [
    [{}, 1800],
    [{ max_runtime_ms: 0 }, 31_536_000],
  ]) {
    const l = await set(t, { task }, [
      { calls: [["crew", { action: "start", tasks: [{ what: "look" }] }]] },
      { say: "DONE" },
    ]);
    await l.pipe("a\n", "--helpers", "1", "--approve", "never");
    const hand = readdirSync(l.root, { recursive: true }).find((f) => f.endsWith("hand.json"));
    assert.equal(JSON.parse(readFileSync(join(l.root, hand), "utf8")).seconds, seconds);
  }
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

/**
 * A maker's server that sums up: Claude by a block, OpenAI in the stream or by
 * its own address. `how.refuse` answers every such request with that status,
 * or never ("hang"); `how.spent` is what summing up says it took.
 */
async function summing(t, api, steps, how = {}) {
  const asked = [];
  let said = 0;
  const usage = how.spent ? { input_tokens: how.spent, output_tokens: 0 } : undefined;
  const server = createServer(async (req, res) => {
    const text = (await req.setEncoding("utf8").toArray()).join("");
    const body = text ? JSON.parse(text) : null;
    if (req.method === "GET") return res.end('{"data":[]}');
    const streamed = body.input?.at(-1)?.type === "compaction_trigger";
    const sums = req.url.endsWith("/responses/compact") || Boolean(body.compaction) || streamed;
    asked.push({ url: req.url, beta: req.headers["anthropic-beta"] ?? "", body, sums });
    if (sums && how.refuse === "hang") return;
    if (sums && how.refuse) return res.writeHead(how.refuse).end('{"error":"NOT-THIS-ONE"}');
    const sealed = { type: "compaction", encrypted_content: "SEALED-OPENAI" };
    if (streamed) {
      const item = { type: "response.output_item.done", item: sealed };
      const end = { type: "response.completed", response: { usage } };
      return res.end(`data: ${JSON.stringify(item)}\n\ndata: ${JSON.stringify(end)}\n\n`);
    }
    if (req.url.endsWith("/responses/compact"))
      return res.end(JSON.stringify({ output: [sealed], usage }));
    if (body.compaction)
      return res.end(
        JSON.stringify({
          content: [{ type: "compaction", content: "SEALED-CLAUDE", signature: "sig" }],
          stop_reason: "compaction",
          usage,
        }),
      );
    const step = steps[said++] ?? { say: "ok" };
    if (step.slow) await new Promise((go) => setTimeout(go, step.slow));
    res.end(speak[api](step, asked.length, body.stream));
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => {
    server.closeAllConnections();
    server.close();
  });
  const url = `http://127.0.0.1:${server.address().port}/v1`;
  const provider = { url, api, key_env: "AGENT_API_KEY", remote_compaction: true, ...how.provider };
  const config = {
    providers: { it: provider },
    ...how.config,
    compaction: { threshold_tokens: 20, keep_recent_tokens: 1, ...how.compaction },
  };
  const l = await set(t, config, []);
  const model = api === "anthropic" ? "it/claude-opus-5-6" : "it/gpt-6.2";
  return { ...l, asked, run: (input, ...more) => l.pipe(input, "--model", model, ...more) };
}

test("Claude and OpenAI sum up a talk themselves, and what they sealed is sent back", async (t) => {
  for (const [api, streamed, seal] of [
    ["anthropic", true, "SEALED-CLAUDE"],
    ["responses", true, "SEALED-OPENAI"],
    ["responses", false, "SEALED-OPENAI"],
  ]) {
    const compaction = { remote_streaming_v2_enabled: streamed };
    const l = await summing(t, api, [{ say: "ONE" }, { say: "TWO" }], { compaction });
    const r = await l.run("a\nb\n/context\n");
    assert.equal(r.code, 0, r.err);
    assert.equal(l.asked.length, 3, r.out);
    assert.match(r.out, /last summed up by remote \(the maker's own\)/);
    const last = l.asked[2].body;
    if (api === "anthropic") {
      assert.deepEqual(l.asked[1].body.compaction, { type: "summarize" });
      assert.match(l.asked[2].beta, /compact-2026-09-04/);
      const [block] = last.messages[0].content;
      assert.deepEqual(block, { type: "compaction", content: seal, signature: "sig" });
    } else if (streamed) {
      assert.match(l.asked[1].url, /\/responses$/);
      // What was asked stays before the sealed block.
      assert.equal(last.input[0].role, "user");
      assert.equal(last.input[1].encrypted_content, seal);
    } else {
      assert.match(l.asked[1].url, /responses\/compact$/);
      assert.equal(last.input[0].encrypted_content, seal);
    }
    assert.doesNotMatch(JSON.stringify(last), /"ONE"/);
  }
});

test("a maker that will not sum up leaves it to the next method, and the talk is whole", async (t) => {
  for (const [api, refuse] of [
    ["anthropic", 400],
    ["anthropic", 404],
    ["anthropic", 429],
    ["anthropic", "hang"],
    ["responses", 400],
    ["responses", 404],
    ["responses", 429],
    ["responses", "hang"],
  ]) {
    const how = {
      refuse,
      compaction: { method_order: ["remote", "soft"] },
      config: { retry: { first_event_seconds: 1, max_retries: 0, base_delay_ms: 1 } },
    };
    const steps = [{ say: "ONE" }, { say: "SOFT-SUMMARY" }, { say: "TWO" }];
    const l = await summing(t, api, steps, how);
    const r = await l.run("a\nb\n/context\n");
    assert.equal(r.code, 0, `${api} ${refuse}: ${r.err}`);
    assert.match(r.out, /could not sum up/);
    assert.match(r.out, /last summed up by soft/);
    const summary = l.asked.filter((a) => !a.sums)[1];
    assert.match(JSON.stringify(summary.body), /"ONE"/, "the talk went in whole");
    const last = JSON.stringify(l.asked.at(-1).body);
    assert.match(last, /SOFT-SUMMARY/);
    assert.match(r.out, /TWO/);
  }
});

test("a server of one's own that fails hands on to the next method", async (t) => {
  const compaction = { method_order: ["remote", "soft"], remote_endpoint: "http://127.0.0.1:9/" };
  const steps = [{ say: "ONE" }, { say: "SOFT-SUMMARY" }, { say: "TWO" }];
  const l = await summing(t, "responses", steps, { compaction });
  const r = await l.run("a\nb\n/context\n");
  assert.equal(r.code, 0, r.err);
  assert.match(r.out, /remote could not sum up/);
  assert.match(r.out, /last summed up by soft/);
  assert.match(JSON.stringify(l.asked.at(-1).body), /SOFT-SUMMARY/);
});

test("what the maker takes to sum up counts in the cost and against the money", async (t) => {
  for (const [api, streamed] of [
    ["anthropic", true],
    ["responses", true],
    ["responses", false],
  ]) {
    for (const spent of [0, 500]) {
      // A dollar a token taken in.
      const how = {
        spent,
        provider: { price: [1_000_000, 0] },
        compaction: { remote_streaming_v2_enabled: streamed },
      };
      const l = await summing(t, api, [{ say: "ONE" }, { say: "TWO" }], how);
      const r = await l.run("a\nb\nc\n", "--budget", "400");
      assert.equal(/budget of this chat is spent/.test(r.out + r.err), spent > 0, r.out + r.err);
    }
  }
});

test("the maker's summary is asked ahead and used when the threshold is reached", async (t) => {
  for (const [async_enabled, asked] of [
    [true, true],
    [false, false],
  ]) {
    const steps = [{ say: "ONE" }, { say: "TWO", input: 200 }, { say: "THREE" }];
    const how = { compaction: { threshold_tokens: 120, async_enabled } };
    const l = await summing(t, "responses", steps, how);
    const r = await l.run("a\nb\nc\n/context\n");
    assert.equal(r.code, 0, r.err);
    assert.equal(l.asked.filter((a) => a.sums).length, 1, r.out);
    assert.equal(/asked ahead/.test(r.out), asked, r.out);
    // Asked ahead, it goes out beside the second question, on either side of it.
    if (!asked) assert.ok(l.asked[2].sums);
    const last = JSON.stringify(l.asked.at(-1).body);
    assert.match(last, /SEALED-OPENAI/);
    assert.equal(/TWO/.test(last), asked);
  }
});

test("after an answer that outgrew the room, auto_continue has the model go on", async (t) => {
  for (const [auto_continue, requests] of [
    [true, 3],
    [false, 1],
  ]) {
    const how = { compaction: { auto_continue } };
    const l = await summing(t, "responses", [{ say: "ONE" }, { say: "DONE" }], how);
    const r = await l.run("a\n");
    assert.equal(r.code, 0, r.err);
    assert.equal(l.asked.length, requests, r.out);
    if (auto_continue)
      assert.match(JSON.stringify(l.asked.at(-1).body.input), /summed up to make room/);
  }
});

test("a handoff that takes too long gives way", async (t) => {
  const steps = [{ say: "ONE" }, { say: "LATE", slow: 3000 }, { say: "QUICK" }, { say: "TWO" }];
  const compaction = { method_order: ["handoff", "soft"], handoff_timeout_seconds: 1 };
  const config = { retry: { max_retries: 0 } };
  const l = await summing(t, "responses", steps, { compaction, config });
  const r = await l.run("a\nb\n/context\n");
  assert.equal(r.code, 0, r.err);
  assert.match(r.out, /handoff could not sum up/);
  assert.match(r.out, /last summed up by soft/);
  assert.match(JSON.stringify(l.asked.at(-1).body), /QUICK/);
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

const give = (...tasks) => ["crew", { action: "start", tasks }];
const offered = (body) => body.tools?.find((x) => x.function.name === "crew")?.function;
/** The requests of helpers, which are not offered helpers of their own. */
const hired = (l) => l.asked.filter((a) => !offered(a.body)).map((a) => a.body);
const asks = (body) => body.messages.filter((m) => m.role === "user").map((m) => String(m.content));
const results = (body) =>
  body.messages.filter((m) => m.role === "tool").map((m) => String(m.content));

test("a helper takes steps one by one, and its answer can be held to a schema", async (t) => {
  const task = { steps: true, structured: true, show_resolved_model_badge: true };
  const schema = { type: "object", required: ["n"], properties: { n: { type: "integer" } } };
  const l = await set(t, { task }, [
    { calls: [give({ steps: ["s1", "s2", "s3", "s4", "s5"], name: "walker" })] },
    { say: "one" },
    { say: "two" },
    { say: "three" },
    { say: "LAST-STEP" },
    { calls: [give({ what: "count", output_schema: schema })] },
    { say: "no numbers here" },
    { say: '```json\n{"n": 3}\n```' },
    { say: "done" },
  ]);
  await l.pipe("a\n", "--helpers", "2");
  const [main] = l.asked;
  assert.ok(offered(main.body).parameters.properties.tasks.items.properties.steps);
  const steps = hired(l)[3];
  // Five steps make four prompts, the first of which carries two.
  assert.deepEqual(asks(steps), ["s1\n\ns2", "s3", "s4", "s5"]);
  assert.match(results(l.asked[5].body)[0], /## walker\n\nLAST-STEP/);
  assert.match(asks(hired(l).at(-1)).at(-1), /That does not do: the answer is not JSON/);
  assert.match(results(l.asked.at(-1).body)[1], /\{"n":3\}/);
});

test("a helper thinks no harder than the chat, and takes only a model it may", async (t) => {
  for (const [more, level] of [
    [{}, "low"],
    [{ cap_effort_at_parent: false }, "high"],
    [{ cap_effort_at_parent: false, max_effort_by_model: { m: "medium" } }, "medium"],
  ]) {
    const config = { chat: { think: "low" }, task: { enable_effort: true, ...more } };
    const l = await set(t, config, [{ calls: [give({ what: "look", effort: "hi" })] }]);
    await l.pipe("a\n", "--helpers", "1");
    assert.equal(hired(l)[0].reasoning_effort, level);
  }
  for (const [allow, taken] of [
    [undefined, true],
    [["it/other"], false],
  ]) {
    const l = await lab(t, [{ calls: [give({ what: "look", model: "it/cheap:minimal" })] }]);
    const config = {
      providers: { it: { url: l.url, key_env: "AGENT_API_KEY" } },
      task: {
        per_call_model: taken ? "on" : true,
        per_call_model_allow: allow,
        eager: "preferred",
      },
    };
    put(l.root, { "config/config.json": JSON.stringify(config) });
    await l.pipe("a\n", "--helpers", "1");
    assert.match(offered(l.asked[0].body).description, /Prefer giving work out/);
    const made = hired(l).map((b) => [b.model, b.reasoning_effort]);
    assert.deepEqual(made, taken ? [["cheap", "minimal"]] : []);
    if (!taken)
      assert.match(results(l.asked[1].body)[0], /it\/cheap is not in task\.per_call_model_allow/);
  }
});

/** A lab whose project has a commit, and where writers can have checkouts. */
async function copying(t, config, steps) {
  const l = await set(t, config, steps);
  const git = (...a) => execFileSync("git", a, { cwd: l.src, encoding: "utf8" });
  git("add", "greet.txt");
  git("-c", "user.name=P", "-c", "user.email=p@example.com", "commit", "-qm", "one");
  Object.assign(l.env, {
    CHECKOUT_BIN: process.env.CHECKOUT_BIN ?? join(import.meta.dirname, "../checkout/checkout"),
    CHECKOUTS_DIR: join(l.root, "work"),
    CHECKOUTS_STATE: join(l.root, "checkouts"),
  });
  return { ...l, git };
}
const written = [
  { calls: [give({ what: "make it", name: "maker", write: true })] },
  { calls: [["write", { path: "made.txt", content: "x\n" }]] },
  { say: "made the file" },
  { say: "fine" },
];

test("writers write in place without isolation, or bring a branch of their own", async (t) => {
  const inside = await copying(t, { task: { isolation_enabled: false } }, written);
  await inside.pipe("a\n", "--helpers", "1", "--approve", "never");
  assert.equal(readFileSync(join(inside.src, "made.txt"), "utf8"), "x\n");
  assert.ok(!existsSync(join(inside.root, "work")));
  assert.equal(inside.git("log", "--format=%s").trim(), "one");
  for (const [commits, subject] of [
    ["generic", "agent: work of maker"],
    ["ai", "made the file"],
  ]) {
    const config = { task: { isolation_merge: "branch", isolation_commits: commits } };
    const l = await copying(t, config, written);
    await l.pipe("a\n", "--helpers", "1", "--approve", "never");
    assert.equal(readFileSync(join(l.src, "made.txt"), "utf8"), "x\n");
    assert.equal(l.git("log", "--format=%s").trim(), `${subject}\none`);
  }
});

test("what is set for a kind of helper holds for that kind", async (t) => {
  const config = {
    task: {
      isolation_enabled: false,
      agent_service_tier_overrides: { scout: "flex" },
      agent_advisor: { scout: "watcher" },
      agent_mcp: { scout: ["one"] },
      prewalk: true,
    },
    models: { smol: "openai/m-large" },
    advisor: { model: "other" },
    tier: { subagent: "priority", advisor: "flex" },
  };
  const l = await lab(t, [
    { calls: [give({ what: "look", kind: "scout", write: true })] },
    { say: "seen" },
    { say: "[]" },
    { calls: [give({ what: "work", write: true })] },
    { calls: [["todo", { op: "init", items: ["a"] }]] },
    { calls: [["write", { path: "made.txt", content: "x" }]] },
    { say: "worked" },
  ]);
  put(l.src, { "server.js": SERVER });
  const servers = { one: ["server.js"], two: ["server.js"] };
  const mcp = Object.entries(servers).map(([n, args]) => [n, { command: process.execPath, args }]);
  put(l.root, { "mcp.json": JSON.stringify({ mcpServers: Object.fromEntries(mcp) }) });
  // Only OpenAI's own names are sent a tier.
  config.providers = { openai: { url: l.url, api: "chat", key_env: "AGENT_API_KEY" } };
  put(l.root, { "config/config.json": JSON.stringify(config) });
  await l.pipe("a\n", "--model", "openai/m", "--helpers", "1", "--mcp", join(l.root, "mcp.json"));
  const [scout, watcher] = hired(l);
  assert.equal(scout.service_tier, "flex");
  assert.equal(watcher.service_tier, "flex", "tier.advisor");
  assert.equal(hired(l)[2].service_tier, "priority", "tier.subagent");
  const tools = scout.tools.map((x) => x.function.name).join(" ");
  assert.match(tools, /one[^ ]*hi/);
  assert.doesNotMatch(tools, /two/);
  assert.equal(watcher.model, "watcher");
  // The generic helper plans with the chat's model and hands over when it writes.
  assert.deepEqual(
    hired(l)
      .slice(2)
      .map((b) => b.model),
    ["m", "m", "m-large"],
  );
});

test("a helper sends a note, and its jobs go to the chat or hold it", async (t) => {
  const job = ["bash", { command: "sleep 30", background: true }];
  const l = await set(t, {}, [
    { calls: [give({ what: "look", name: "teller" })] },
    { calls: [["message", { to: "main", text: "HALFWAY" }]] },
    { calls: [job] },
    { say: "looked" },
    { say: "fine" },
    { say: "fine" },
  ]);
  await l.pipe("a\n", "--helpers", "1", "--approve", "never");
  const main = l.asked.filter((a) => offered(a.body)).map((a) => a.body);
  assert.match(results(main[1])[0], /looked\n\[jobs handed to you, still running: job-1\]/);
  assert.match(
    main.map(content).join("\n"),
    /A note from the helper teller, not from the person:\]\nHALFWAY/,
  );
  const held = await set(t, { task: { pending_jobs: "block", peer_messaging: false } }, [
    { calls: [give({ what: "look" })] },
    { calls: [job] },
    { say: "looked" },
    { calls: [["job", { action: "stop", name: "job-1" }]] },
    { say: "stopped it" },
  ]);
  await held.pipe("a\n", "--helpers", "1", "--approve", "never");
  const [first, , , told] = hired(held);
  assert.ok(!first.tools.some((x) => x.function.name === "message"));
  assert.match(asks(told).at(-1), /Still running: job-1/);
});

// The helpers of this chat that are there after 1.5 seconds; a busy machine gets
// longer to come down to `there`.
const stayers = (l, there, found) => {
  for (let tries = 0; tries < 20; tries++) {
    execFileSync("sleep", [tries ? "0.5" : "1.5"]);
    const { stdout } = spawnSync("pgrep", ["-f", `hand .*${basename(l.root)}.*stayer`], {
      encoding: "utf8",
    });
    found.splice(0, found.length, ...stdout.split("\n").filter(Boolean));
    if (found.length <= there) return;
  }
};

test("a helper with nothing to do stays for a while, unless too many do", async (t) => {
  for (const [task, there] of [
    [{}, 1],
    [{ agent_idle_ttl_ms: 0 }, 1],
    [{ agent_idle_ttl_ms: 300 }, 0],
  ]) {
    const found = [];
    const steps = [
      { calls: [give({ what: "look", name: "stayer" })] },
      { say: "looked" },
      { say: "fine", meanwhile: () => stayers(l, there, found) },
    ];
    const l = await set(t, { task }, steps);
    await l.pipe("a\n", "--helpers", "1", "--approve", "never");
    assert.equal(found.length, there, `${JSON.stringify(task)}: ${found}`);
  }
});

const sure = { say: '{"route":"prewalk","probability":0.9}' };
const plan = { calls: [["todo", { op: "init", items: ["a"] }]] };
const change = { calls: [["write", { path: "made.txt", content: "x" }]] };

test("a judge decides which task is handed over, and which parts go at once", async (t) => {
  const models = { judge: "weigher", big: "m-large", cheap: "m-small" };
  const run = async (config, steps, input = "big job\n") => {
    const l = await set(t, { models, ...config }, steps);
    const { out } = await l.pipe(input, "--approve", "never");
    return { l, out, models: l.asked.map((a) => a.body.model) };
  };
  const auto = { prewalk: { auto: "on", auto_target: "cheap" } };
  const worth = [
    sure,
    plan,
    change,
    { say: "done" },
    { say: '{"route":"primary","probability":0.9}' },
  ];
  const on = await run(auto, worth, "big job\nthen this\n");
  // The next task is judged on the model the first one started with.
  assert.deepEqual(on.models, ["weigher", "m", "m", "m-small", "weigher", "m"]);
  assert.match(content(on.l.asked[0].body), /big job/);
  const unsure = await run(auto, [{ say: '{"route":"prewalk","probability":0.5}' }, change]);
  assert.deepEqual(unsure.models, ["weigher", "m", "m"]);
  const escalate = { prewalk: { auto: "escalate", from: "big", auto_target: "@initial" } };
  const up = await run(escalate, [sure, plan, change]);
  assert.deepEqual(up.models, ["weigher", "m-large", "m-large", "m"]);
  const told = await run({ prewalk: { auto: "suggest" } }, [sure]);
  assert.deepEqual(told.models, ["weigher", "m"]);
  const none = await set(t, auto, [change]);
  await none.pipe("a\n", "--approve", "never");
  assert.equal(none.asked[0].body.model, "m");
  const parts = await run({ task: { auto_parallel: true } }, [
    { say: '{"parts":["left","right"]}' },
  ]);
  assert.match(content(parts.l.asked[1].body), /at the same time[^]*- left\n- right/);
  const suggested = await run({ task: { auto_parallel: "suggest" } }, [
    { say: '{"parts":["left","right"]}' },
  ]);
  assert.match(suggested.out, /parts could be done at the same time: left; right/);
  assert.ok(!content(suggested.l.asked[1].body).includes("at the same time"));
  const helped = {
    models,
    task: { agent_prewalk_auto: { task: "cheap" }, isolation_enabled: false },
  };
  const hand = await set(t, helped, [
    { calls: [give({ what: "work", write: true })] },
    sure,
    plan,
    change,
    { say: "worked" },
  ]);
  await hand.pipe("a\n", "--helpers", "1", "--approve", "never");
  assert.deepEqual(
    hired(hand).map((b) => b.model),
    ["weigher", "m", "m", "m-small"],
  );
});

test("/prewalk restart goes back to the model that plans", async (t) => {
  const config = { models: { big: "m-large" }, prewalk: { from: "big", into: "m" } };
  const l = await set(t, config, [{ say: "a" }, { say: "b" }]);
  const r = await l.pipe("/prewalk restart\na\n");
  assert.match(r.out, /planning with big; m takes over/);
  assert.equal(l.asked[0].body.model, "m-large");
});

test("helpers call helpers of their own, down to task.max_recursion_depth", async (t) => {
  const steps = [
    { calls: [give({ what: "lead", name: "lead" })] },
    { calls: [give({ what: "dig", name: "digger" })] },
    { say: "DUG" },
    { say: "led" },
  ];
  const l = await set(
    t,
    { task: { max_recursion_depth: 2, show_resolved_model_badge: true } },
    steps,
  );
  const r = await l.pipe("a\n/crew\n", "--helpers", "2");
  const [, lead, digger] = l.asked.map((a) => a.body);
  assert.ok(offered(lead));
  assert.ok(!offered(digger));
  assert.match(results(l.asked[3].body)[0], /## digger\n\nDUG/);
  assert.match(r.out, /lead  done[^\n]*\[m\]/);
});

test("a kind of helper sums up at its own threshold, and Claude keeps its prompt as long as said", async (t) => {
  const task = {
    agent_compaction_threshold_overrides: { task: 50 },
    agent_prewalk: { task: "m-large" },
  };
  const config = { task, compaction: { method_order: ["shake"], keep_recent_tokens: 1 } };
  const l = await set(t, config, [
    { calls: [give({ what: "work" })] },
    { calls: [read("big.txt")] },
    { calls: [read("greet.txt")] },
    { say: "worked" },
  ]);
  put(l.root, { "src/big.txt": "a line of the file\n".repeat(300) });
  await l.pipe("a\n", "--helpers", "1");
  assert.match(content(l.asked[3].body), /Output truncated to save room/);
  // It was also armed to hand over, and was asked for a plan first.
  assert.match(content(l.asked[2].body), /write your plan as a list of steps/);
  for (const [keep, sent] of [
    ["long", { type: "ephemeral", ttl: "1h" }],
    [undefined, { type: "ephemeral" }],
    ["none", undefined],
  ]) {
    const config = { task: { agent_cache_retention_overrides: { task: keep } } };
    const c = await signing(t, "anthropic", config, [
      { calls: [give({ what: "look" })] },
      { say: "seen" },
    ]);
    await c.run("a\n", "--helpers", "1");
    assert.deepEqual(c.asked[1].cache_control, sent);
    assert.deepEqual(c.asked[0].cache_control, { type: "ephemeral" });
  }
});

test("omp's costlier choices are taken with one setting", async (t) => {
  for (const [config, omp] of [
    [{}, false],
    [{ defaults: { set: "omp" } }, true],
  ]) {
    // A short wait, so that a warming chat shows itself at once.
    const cache = { warmEvery: 1, warmMost: 1 };
    // The likely next question has its own test; it would be one more request here.
    const composer = { predictions: false };
    const l = await copying(t, { ...config, cache, composer }, [{ say: "first" }, { say: "." }]);
    put(l.root, { "config/memory/everywhere.md": "- KNOWN-FACT\n" });
    // The band composer has no second › prompt. Stay idle through the
    // one-second warm interval after the answer, then exit normally.
    const r = await l.type([
      ["› ", "hi\r"],
      ["first", "\x04", 3],
    ]);
    assert.equal(r.code, 0, r.err + r.out);
    const [{ body }] = l.asked;
    assert.equal(body.reasoning_effort === "high", omp);
    assert.equal(!body.tools.some((x) => x.function.name === "memory"), omp);
    assert.equal(!/KNOWN-FACT/.test(content(body)), omp);
    // omp also asks what may come next; the warming request wants one token.
    assert.equal(l.asked.filter((x) => x.body.max_tokens === 1).length, omp ? 1 : 0);
    const writer = await copying(t, config, written);
    await writer.pipe("a\n", "--helpers", "1", "--approve", "never");
    assert.equal(existsSync(join(writer.root, "work")), !omp);
  }
});

test("defaults.set omp takes omp's order of compaction; thoughts show unless hidden", async (t) => {
  for (const [config, pictures] of [
    [{}, false],
    [{ defaults: { set: "omp" } }, true],
  ]) {
    const long = Array.from({ length: 2000 }, (_, k) =>
      [...String(k)].map((d) => "abcdefghij"[d]).join(""),
    ).join(" lorem ");
    const more = { ...config, compaction: { keep_recent_tokens: 1, async_enabled: false } };
    const l = await set(t, more, [{ say: long }, { say: "two" }, { say: "SUMMARY" }]);
    const r = await l.pipe("one\ntwo\n/compact\n");
    assert.equal(/snapcompact \(\d+ picture/u.test(r.out), pictures, r.out);
  }
  for (const [hide_thinking, seen] of [
    [false, true],
    [true, false],
  ]) {
    const l = await set(t, { chat: { hide_thinking } }, [{ think: "PONDERING", say: "done" }]);
    const r = await l.pipe("a\n");
    assert.equal(r.out.includes("PONDERING"), seen, r.out);
  }
});

const listing = ["todo", { op: "init", items: ["one"] }];

test("the list of steps is offered, asked for and kept up as todo says", async (t) => {
  const off = await set(t, { todo: { enabled: false } }, []);
  await off.pipe("a\n");
  assert.ok(!off.asked[0].body.tools.some((x) => x.function.name === "todo"));
  const eager = await set(t, { todo: { eager: "always" } }, []);
  await eager.pipe("a\nb\n");
  assert.match(asks(eager.asked[0].body)[0], /Before anything else, write the list/);
  assert.doesNotMatch(asks(eager.asked[1].body)[1], /Before anything else/);
  const writes = Array.from({ length: 11 }, (_, k) => ({
    calls: [["write", { path: `f${k}.txt`, content: "x" }]],
  }));
  for (const [nudges, told] of [
    ["capped", true],
    ["off", false],
  ]) {
    const todo = { reminders: true, remindersMax: 1, mid_run_nudges: nudges };
    const l = await set(t, { todo }, [{ calls: [listing] }, ...writes, { say: "done" }]);
    const r = await l.pipe("a\n", "--approve", "never");
    const last = asks(l.asked[12].body).join("\n");
    assert.equal(/has not changed for a while/.test(last), told);
    // The list is left open: it is brought up once, and no more.
    assert.match(r.out, /reminding \(1 of 1\)/);
    assert.equal(l.asked.length, 14);
  }
});

test("after enough work a lesson is written down in a turn of its own", async (t) => {
  const work = [{ calls: [read("greet.txt"), read("greet.txt")] }, { say: "done" }];
  const lesson = [{ calls: [["learn", { memory: "GREETINGS-ARE-SHORT" }]] }, { say: "noted" }];
  const on = { autolearn: { enabled: true, auto_continue: true, min_tool_calls: 2 } };
  const l = await set(t, on, [...work, ...lesson]);
  await l.pipe("a\n");
  assert.match(l.asked[0].body.messages[0].content, /write it down with `learn`/);
  assert.deepEqual(
    l.asked[2].body.tools.map((x) => x.function.name),
    ["learn", "manage_skill"],
  );
  assert.match(content(l.asked[2].body), /greet\.txt/);
  const next = await l.pipe("/memory view\n");
  assert.match(next.out, /GREETINGS-ARE-SHORT/);
  for (const autolearn of [
    { enabled: true },
    { enabled: true, auto_continue: true, min_tool_calls: 3 },
  ]) {
    const quiet = await set(t, { autolearn }, work);
    await quiet.pipe("a\n");
    assert.equal(quiet.asked.length, 2);
  }
});

test("sharpshooter is the decision files, by its own settings", async (t) => {
  const config = {
    memory: { backend: "x", kind: "sharpshooter" },
    models: { smol: "m-small" },
    sharpshooter: { min_prompt_length: 4, interval_minutes: 0 },
  };
  const l = await set(t, config, [
    { say: "ok" },
    { say: '{"found":[{"kind":"style","text":"TABS"}]}' },
  ]);
  await l.pipe("use tabs\n");
  for (let k = 0; l.asked.length < 3 && k < 100; k += 1)
    await new Promise((r) => setTimeout(r, 100));
  const looked = l.asked.find((a) => /You read one message/u.test(a.body.messages[0].content));
  assert.equal(looked.body.model, "m-small");
});

/** What runs while the stand-in server holds an answer back. */
const meanwhileRuns = (pattern, found) => () => {
  execFileSync("sleep", ["1.5"]);
  found.push(
    spawnSync("pgrep", ["-f", pattern], { encoding: "utf8" }).stdout.split("\n").filter(Boolean),
  );
};

test("of helpers that wait, no more stay than max_idle_agents says", async (t) => {
  for (const [task, there] of [
    [{}, 2],
    [{ max_idle_agents: 1 }, 1],
  ]) {
    const found = [];
    const steps = [
      { calls: [give({ what: "look", name: "stayer-a" }, { what: "see", name: "stayer-b" })] },
      { say: "looked" },
      { say: "seen" },
      { say: "fine", meanwhile: () => stayers(l, there, found) },
    ];
    const l = await set(t, { task }, steps);
    await l.pipe("a\n", "--helpers", "2", "--approve", "never");
    assert.equal(found.length, there, JSON.stringify(found));
  }
});

test("with prompt_cache_fanout the second helper waits for the first's first word", async (t) => {
  for (const [prompt_cache_fanout, started] of [
    [true, 0],
    [false, 1],
  ]) {
    const found = [];
    const config = { task: { prompt_cache_fanout } };
    const l = await set(t, config, [
      { calls: [give({ what: "look", name: "first-one" }, { what: "see", name: "later-one" })] },
      { say: "looked", meanwhile: meanwhileRuns("hand .*later-one", found) },
    ]);
    await l.pipe("a\n", "--helpers", "2", "--approve", "never", "--model", "gpt-5.6");
    assert.equal(found[0].length, started, JSON.stringify(found));
  }
});

test("a helper has the language server only where enable_lsp says so", async (t) => {
  for (const [task, has] of [
    [{}, false],
    [{ enable_lsp: true }, true],
  ]) {
    const l = await set(t, { task }, [{ calls: [give({ what: "look" })] }]);
    await l.pipe("a\n", "--helpers", "1", "--approve", "never");
    assert.equal(
      hired(l)[0].tools.some((x) => x.function.name === "lsp"),
      has,
    );
  }
});

test("a kind of helper is held to the stored accounts of its pool", async (t) => {
  const steps = [{ calls: [give({ what: "look" })] }];
  const l = await lab(t, steps);
  const providers = { it: { url: l.url, key_env: "AGENT_API_KEY" } };
  const task = { agent_account_pools: { task: { it: ["work"] } } };
  // Kept as a file on Linux, in the stand-in keychain on a Mac.
  const account = `${new URL(l.url).host}#work`;
  const name = createHash("sha256").update(account).digest("hex");
  put(l.root, {
    "config/config.json": JSON.stringify({ providers, task }),
    [`home/.local/share/agent/secrets/agent-chat-${name}`]: "K-WORK",
    "config/bench-keychain": `agent-chat/${account}\tK-WORK\n`,
  });
  l.env.HOME = join(l.root, "home");
  await l.pipe("a\n", "--helpers", "1", "--approve", "never", "--model", "it/m");
  assert.equal(l.asked[0].auth, "Bearer k-1");
  assert.equal(l.asked[1].auth, "Bearer K-WORK");
});

test("a helper is asked beside its work how far it is", async (t) => {
  const task = { completion_probe: true, completion_probe_seconds: 1 };
  const l = await set(t, { task }, [
    { calls: [give({ what: "look", name: "prober" })] },
    { calls: [["bash", { command: "sleep 2" }]] },
    { say: "40%" },
    { say: "looked" },
  ]);
  await l.pipe("a\n", "--helpers", "1", "--approve", "never");
  assert.match(asks(l.asked[2].body).at(-1), /how far along is it/);
  assert.doesNotMatch(content(l.asked[3].body), /how far along/);
  const file = join(l.root, "state", l.state()[0], "crew", "prober", "estimate");
  assert.equal(readFileSync(file, "utf8"), "40");
});

test("with cross_instance a chat writes a note to another chat", async (t) => {
  const steps = [{ say: "first" }];
  const l = await set(t, { task: { cross_instance: true } }, steps);
  await l.pipe("a\n");
  const other = l.state()[0];
  const note = ["message", { to: `chat:${other}`, text: "HELLO-OVER" }];
  steps.push({ calls: [note] }, { say: "sent it" });
  await l.pipe("b\n", "--approve", "never");
  const folder = join(l.root, "state", other);
  const mail = readdirSync(folder).filter((n) => n.startsWith("mail-"));
  assert.match(readFileSync(join(folder, mail[0]), "utf8"), /note from the chat [^]*HELLO-OVER/);
  const plain = await set(t, {}, []);
  await plain.pipe("a\n");
  assert.ok(!plain.asked[0].body.tools.some((x) => x.function.name === "message"));
});

test("a judge slower than escalate_timeout_ms moves nothing", async (t) => {
  for (const [wait, moved] of [
    ["0", true],
    ["2", false],
  ]) {
    const prewalk = { auto: "escalate", from: "big", auto_target: "cheap" };
    const models = { judge: "weigher", big: "m-large", cheap: "m-small" };
    const l = await set(t, { models, prewalk: { ...prewalk, escalate_timeout_ms: 1000 } }, [
      { ...sure, meanwhile: () => execFileSync("sleep", [wait]) },
    ]);
    await l.pipe("big job\n", "--approve", "never");
    assert.equal(l.asked[1].body.model, moved ? "m-large" : "m");
  }
});

test("with notes-backed windows the talk goes on from the notes, and all of it can be read", async (t) => {
  const compaction = { experimental_context_management: true };
  const l = await set(t, { compaction: { ...compaction, keep_recent_tokens: 1 } }, [
    { say: "FIRST-ANSWER" },
    { calls: [["context_notes", { text: "NOTE-TO-SELF" }]] },
    { calls: [["new_context", {}]] },
    { calls: [["read", { path: "history://current/full" }]] },
    { say: "done" },
  ]);
  const r = await l.pipe("OLD-QUESTION\nNEW-REQUEST\n/context\n", "--approve", "never");
  assert.equal(r.code, 0, r.err);
  const names = l.asked[0].body.tools.map((x) => x.function.name);
  assert.ok(names.includes("new_context"));
  const fresh = content(l.asked[3].body);
  assert.match(fresh, /A new context window[^]*NOTE-TO-SELF[^]*NEW-REQUEST/);
  assert.doesNotMatch(fresh, /FIRST-ANSWER/);
  assert.match(results(l.asked[4].body).at(-1), /OLD-QUESTION[^]*FIRST-ANSWER/);
  assert.match(r.out, /last summed up by a new context window/);
  // Near the threshold it is told once to save.
  const rounds = [{ calls: [read("greet.txt")] }, { calls: [read("greet.txt")] }];
  const full = await set(t, { compaction: { ...compaction, threshold_tokens: 120 } }, rounds);
  await full.pipe("a\n");
  assert.equal(content(full.asked.at(-1).body).split("nearly full").length, 2);
  const plain = await set(t, {}, []);
  await plain.pipe("a\n");
  assert.ok(!plain.asked[0].body.tools.some((x) => x.function.name === "new_context"));
});

const low = (kind) => ({
  [`${kind}-limit-tokens`]: "1000",
  [`${kind}-remaining-tokens`]: "50",
});

test("a model down to the reserve of its limits gives way, as usage_reserve_policy says", async (t) => {
  for (const [retry, headers, models] of [
    [{}, low("x-ratelimit"), ["a", "a"]],
    [{ usage_aware_fallback: true }, low("x-ratelimit"), ["a", "b"]],
    [{ usage_aware_fallback: true, usage_reserve_policy: "auto" }, low("x-ratelimit"), ["a", "b"]],
    [{ usage_aware_fallback: true, usage_reserve_pct: 2 }, low("x-ratelimit"), ["a", "a"]],
    [
      { usage_aware_fallback: true },
      {
        "anthropic-ratelimit-requests-limit": "50",
        "anthropic-ratelimit-requests-remaining": "1",
        "retry-after": "600",
      },
      ["a", "b"],
    ],
    [
      { usage_aware_fallback: true, usage_reserve_policy: "fail-closed" },
      low("x-ratelimit"),
      ["a"],
    ],
  ]) {
    const l = await lab(t, [{ say: "one", headers }, { say: "two" }]);
    const providers = { it: { url: l.url, key_env: "AGENT_API_KEY" } };
    const chains = { fallback_chains: { "it/a": ["it/b"] } };
    const config = { providers, retry: { ...chains, ...retry } };
    put(l.root, { "config/config.json": JSON.stringify(config) });
    const r = await l.pipe("a\nb\n", "--model", "it/a");
    assert.deepEqual(
      l.asked.map((x) => x.body.model),
      models,
      `${JSON.stringify(retry)}: ${r.out}`,
    );
    if (models.length === 1) assert.match(r.out, /kept in reserve/);
  }
});

test("OpenRouter is asked what is left of a key, unless usage.refreshInterval is off", async (t) => {
  const own = (account) => ({ accountPolicies: [{ account, reservePct: 2 }] });
  for (const [refreshInterval, auth, model] of [
    [undefined, {}, "b"],
    ["off", {}, "a"],
    // 5% is left: a reserve of 2 for this provider keeps the key in use.
    [undefined, own({ provider: "openrouter" }), "a"],
    [undefined, own({ provider: "openrouter", accountId: "nobody" }), "b"],
  ]) {
    const steps = [{ say: "one" }];
    steps.key = { data: { limit: 10, limit_remaining: 0.5 } };
    const l = await lab(t, steps);
    const providers = { openrouter: { url: l.url, key_env: "AGENT_API_KEY" } };
    const retry = {
      usage_aware_fallback: true,
      fallback_chains: { "openrouter/a": ["openrouter/b"] },
    };
    const config = { providers, retry, auth, usage: { refreshInterval } };
    put(l.root, { "config/config.json": JSON.stringify(config) });
    await l.pipe("a\n", "--model", "openrouter/a");
    assert.equal(l.asked[0].body.model, model);
  }
});

test("with speculative_launch a helper that only looks starts while its call still comes", async (t) => {
  const look = (more) => [
    "crew",
    { tasks: [{ what: "look", name: "early-one", ...more }], background: true },
  ];
  for (const [task, args, approve, early] of [
    [{ speculative_launch: true }, { write: false }, "never", true],
    [{ speculative_launch: true }, { write: false }, "changes", true],
    [{}, { write: false }, "never", false],
    [{ speculative_launch: true }, { write: true }, "never", false],
    [{ speculative_launch: true }, { write: false }, "always", false],
  ]) {
    let started = 0;
    let helper = 0;
    const l = await set(t, { task }, [
      {
        calls: [look(args)],
        later: [" "],
        wait: 3000,
        meanwhile: () => (started = Date.now()),
      },
      { say: "looked", meanwhile: () => (helper = Date.now()) },
    ]);
    const r = await l.pipe("a\n", "--helpers", "1", "--approve", approve);
    const note = `${JSON.stringify([task, args, approve])}: ${helper - started} ${r.out}`;
    if (early) assert.ok(helper && helper - started < 2500, note);
    else assert.ok(!helper || helper - started >= 3000, note);
    // The call takes up the helper it had started, and makes no second one.
    if (early)
      assert.equal(
        l.asked.filter((a) => a.body.tools?.some((x) => x.function.name === "crew")).length,
        2,
      );
  }
});

test("task.worker_threads is taken and changes nothing", async (t) => {
  const l = await set(t, { task: { worker_threads: 8 } }, []);
  const r = await l.pipe("a\n");
  assert.equal(r.code, 0, r.err);
  assert.match(r.out, /worker_threads changes nothing/);
});

/// The pictures in a request, checked to be sound PNG files.
function pictured(body) {
  const out = [];
  for (const m of body.messages)
    for (const part of Array.isArray(m.content) ? m.content : []) {
      if (part.type !== "image_url") continue;
      const png = Buffer.from(part.image_url.url.split(",")[1], "base64");
      assert.equal(png.subarray(1, 4).toString(), "PNG");
      let at = 8;
      let data;
      let size;
      while (at < png.length) {
        const n = png.readUInt32BE(at);
        const kind = png.subarray(at + 4, at + 8).toString();
        assert.equal(
          png.readUInt32BE(at + 8 + n),
          zlib.crc32(png.subarray(at + 4, at + 8 + n)),
          kind,
        );
        if (kind === "IHDR") size = [png.readUInt32BE(at + 8), png.readUInt32BE(at + 12)];
        if (kind === "IDAT") data = zlib.inflateSync(png.subarray(at + 8, at + 8 + n));
        at += n + 12;
      }
      assert.equal(data.length, size[1] * (Math.ceil(size[0] / 4) + 1));
      // Something is written on it.
      assert.ok(data.some((b) => b !== 255 && b !== 0));
      out.push({ size, data });
    }
  return out;
}

test("snapcompact draws the older talk onto pictures, and asks no model", async (t) => {
  const word = Array.from({ length: 2000 }, (_, k) =>
    [...String(k)].map((d) => "abcdefghij"[d]).join(""),
  ).join(" lorem ");
  const compaction = { keep_recent_tokens: 1, method_order: ["snapcompact", "soft"] };
  const l = await set(t, { compaction }, [
    { say: `first answer ${word}` },
    { say: "second answer" },
    { say: "third" },
    { say: "fourth" },
  ]);
  const r = await l.pipe("one\ntwo\n/compact\nthree\n/context\n/compact snapcompact\nfour\n");
  assert.match(r.out, /summed up by snapcompact \(2 pictures\)/, r.out.slice(-1500));
  assert.equal(l.asked.length, 4, r.out);
  const after = l.asked[2].body;
  const [picture] = pictured(after);
  assert.equal(pictured(after).length, 2);
  assert.equal(picture.size[0], 1092);
  const lead = after.messages[1].content[0].text;
  assert.match(lead, /archived below/);
  assert.match(lead, /What the person asked[^]*- one/);
  // The long answer is in the picture and no longer in words.
  assert.ok(JSON.stringify(after.messages).split("lorem").length < 40);
  // A second archive is drawn from the first's text, not from its pictures.
  assert.match(l.asked[3].body.messages[1].content[0].text, /- one[^]*- two/);
});

test("snapcompact gives way where the model or the font cannot serve", async (t) => {
  for (const [more, talk] of [
    [{ chat: { pictures: false } }, "one"],
    [{}, "écrit"],
  ]) {
    const l = await set(
      t,
      { compaction: { keep_recent_tokens: 1, method_order: ["snapcompact", "soft"] }, ...more },
      [{ say: "a" }, { say: "b" }, { say: "the summary" }],
    );
    const r = await l.pipe(`${talk}\ntwo\n/compact\n`);
    assert.match(r.out, /summed up by soft/, r.out);
    assert.equal(l.asked.length, 3);
  }
});

test("snapcompact.tool_results and system_prompt draw what they name", async (t) => {
  const l = await set(t, { snapcompact: { tool_results: true, system_prompt: "all" } }, [
    { calls: [["bash", { command: "seq 1 4000" }]] },
    { say: "done" },
  ]);
  await l.pipe("run it\n", "--approve", "never");
  const [first, second] = l.asked.map((a) => a.body);
  assert.match(first.messages[0].content, /are in the pictures of the first message/);
  assert.ok(pictured(first).length >= 1);
  assert.match(second.messages.find((m) => m.role === "tool").content, /drawn in the picture/);
  assert.ok(pictured(second).length >= 2);
});

test("/loop goes on while or until its command says, and ends when it hangs", async (t) => {
  const count = "n=$(cat c 2>/dev/null || echo 0); echo $((n+1)) > c; [ $n -lt 2 ]";
  const l = await set(t, {}, [{ say: "one" }, { say: "two" }]);
  const r = await l.pipe(`/loop --while '${count}' more\n`);
  assert.equal(l.asked.length, 2, r.out);
  assert.match(r.out, /\/loop ends: the condition is met/);
  const u = await set(t, {}, [{ say: "one" }]);
  await u.pipe("/loop 3 --until 'test -e c && true || { touch c; false; }' more\n");
  assert.equal(u.asked.length, 1);
  const hung = await set(t, { loop: { condition_timeout_ms: 500 } }, []);
  const h = await hung.pipe("/loop --while 'sleep 20' more\n");
  assert.equal(hung.asked.length, 0, h.out);
  assert.match(h.out, /the condition did not end/);
});

test("a loop condition with no time limit is ended by Ctrl-C and by Escape", async (t) => {
  for (const key of ["\x03", "\x1b"]) {
    const l = await set(
      t,
      { loop: { conditionTimeoutMs: 0 }, input: { confirmInterrupt: false } },
      [],
    );
    const r = await l.type([
      ["› ", "/loop --while 'sleep 100' more\r"],
      ["more", key, 1.5],
      ["stopped by the person", "\x04"],
    ]);
    assert.equal(r.code, 0, r.err + r.out);
    assert.match(r.out, /the condition did not end: stopped by the person/);
    assert.equal(l.asked.length, 0);
  }
});

test("a model takes the prompt template that names it, and tools told in the prompt", async (t) => {
  const l = await set(t, { systemPromptTemplates: { nope: "no.md", gpt: "t.md" } }, []);
  writeFileSync(join(l.src, "t.md"), "TEMPLATE-WORDS {root}");
  await l.pipe("a\n", "--model", "gpt-x");
  assert.match(l.asked[0].body.messages[0].content, /^TEMPLATE-WORDS \//);
  for (const [word, model, inline] of [
    ["on", "m", true],
    ["auto", "gemini-x", true],
    ["auto", "m", false],
    ["off", "gemini-x", false],
  ]) {
    const i = await set(t, { chat: { inline_tool_descriptors: word } }, []);
    await i.pipe("a\n", "--model", model);
    const { messages, tools } = i.asked[0].body;
    const read = tools.find((x) => x.function.name === "read").function;
    assert.equal(!read.description, inline, `${word} ${model}`);
    assert.equal(/## read\n/u.test(messages[0].content), inline);
  }
});

test("code blocks are left out of thoughts, and an outside pad replaces reasoning", async (t) => {
  for (const [prose_only_thinking, kept] of [
    [false, true],
    [true, false],
  ]) {
    const l = await set(t, { chat: { prose_only_thinking } }, [
      { think: "BEFORE ```\nSECRET-CODE\n``` AFTER `x`", say: "done" },
    ]);
    const r = await l.pipe("a\n");
    assert.match(r.out, /BEFORE[^]*AFTER `x`/);
    assert.equal(r.out.includes("SECRET-CODE"), kept, r.out);
  }
  const call = { calls: [["scratchpad", { thoughts: "PRIVATE" }]] };
  const l = await set(t, { chat: { external_thinking: true, think: "high" } }, [
    call,
    { say: "done" },
  ]);
  const r = await l.pipe("a\n");
  const [first, second] = l.asked.map((a) => a.body);
  assert.equal(first.reasoning_effort, "none");
  assert.ok(first.tools.some((x) => x.function.name === "scratchpad"));
  assert.equal(second.messages.at(-1).content, "noted");
  assert.ok(!r.out.includes("PRIVATE"), r.out);
});

test("rules that ship with the program, and rules a judge is asked", async (t) => {
  const shipped = await set(t, { ttsr: { builtin_rules: true } }, [
    { say: "It is not implemented yet." },
    { say: "done" },
  ]);
  await shipped.pipe("a\n");
  assert.match(content(shipped.asked[1].body), /no stubs/);
  const rules = { watch: [{ question: "Does it give up?", say: "DO-NOT-GIVE-UP" }] };
  for (const [ttsr, judged] of [
    [{ judge: "on" }, true],
    [{ judge: "off" }, false],
    [{}, false],
  ]) {
    const steps = judged ? [{ say: "I give up" }, { say: "yes" }, { say: "ok" }] : [];
    const l = await set(t, { ttsr }, steps);
    put(l.src, { ".agent/config.json": JSON.stringify(rules) });
    await l.pipe("a\n");
    assert.equal(l.asked.length, judged ? 3 : 1);
    if (judged) {
      assert.match(content(l.asked[1].body), /Does it give up\?\nAnswer yes or no/);
      assert.match(content(l.asked[2].body), /DO-NOT-GIVE-UP/);
    }
  }
});

test("steering_target aside answers what is typed at once, and steers only requests", async (t) => {
  const l = await set(t, { chat: { steering_target: "aside" } }, [
    { calls: [["bash", { command: "sleep 2; echo BUSY" }]] },
    { say: "Green it is. <inject>Paint it green.</inject>" },
    { say: "ALL-STEPS-DONE" },
  ]);
  const r = await l.type(
    [
      ["› ", "go\r"],
      ["sleep 2", "make it green\r"],
      ["ALL-STEPS-DONE", "\x04"],
    ],
    "--approve",
    "never",
  );
  assert.equal(r.code, 0, r.err + r.out);
  assert.match(content(l.asked[1].body), /typed while you were at it[^]*Now: make it green/);
  const last = l.asked[2].body.messages.at(-1);
  assert.deepEqual([last.role, last.content], ["user", "Paint it green."], r.out);
});

test("a goal shows its tokens, and goes on only in the modes named", async (t) => {
  for (const [goal, shown] of [
    [{ continuation_modes: [] }, true],
    [{ continuation_modes: [], status_in_footer: false }, false],
  ]) {
    const l = await set(t, { goal }, [{ say: "ONE-ANSWER" }]);
    const r = await l.type([
      ["› ", "/goal paint\r"],
      ["ONE-ANSWER", ""],
      ["› ", "\x04"],
    ]);
    assert.equal(r.code, 0, r.err + r.out);
    assert.equal(l.asked.length, 1, r.out);
    if (shown) assert.match(r.out, /goal 107 tokens/u);
    else assert.doesNotMatch(r.out, /goal [0-9]+ tokens/u);
  }
});

test("offline keeps the advisor at the chat's provider, and a judge has its time", async (t) => {
  for (const [offline, model] of [
    [false, "far/watcher"],
    [true, "near/m"],
  ]) {
    const l = await set(
      t,
      { models: { offline }, advisor: { enabled: true, model: "far/watcher" } },
      [{ say: "done" }, { say: '{"notes":[]}' }],
    );
    await l.pipe("a\n", "--model", "near/m");
    assert.equal(l.asked[1].body.model, model);
  }
  const slow = { say: '{"1":0.9}', meanwhile: () => new Promise((r) => setTimeout(r, 2500)) };
  const l = await set(t, { find: { enabled: "on" }, judgment: { attempt_timeout_ms: 1000 } }, [
    { calls: [["find", { query: "where the retry delay grows" }]] },
    slow,
    slow,
    slow,
    slow,
  ]);
  put(l.src, { "net.js": "function backoff(n) {\n  return 2 ** n; // retry delay grows\n}\n" });
  await l.pipe("go\n");
  assert.match(content(l.asked.at(-1).body), /judge requests failed/);
});

test("thinking titles and progress updates are asked of Claude models that write them", async (t) => {
  const asked = [];
  const server = createServer(async (req, res) => {
    const text = (await req.setEncoding("utf8").toArray()).join("");
    if (req.method !== "GET")
      asked.push({ beta: req.headers["anthropic-beta"], body: JSON.parse(text) });
    res.writeHead(400).end("no");
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => {
    server.closeAllConnections();
    server.close();
  });
  const url = `http://127.0.0.1:${server.address().port}/v1`;
  for (const [chat, model, display] of [
    [{ thinking_titles: true }, "claude-opus-4-6", "titles"],
    [{ thinking_progress_updates: true }, "claude-opus-5-5", "updates"],
    [{ thinking_progress_updates: true }, "claude-opus-4-6", "summarized"],
    [{ thinking_titles: true, omit_thinking: true }, "claude-opus-5-5", "omitted"],
    [{}, "claude-opus-5-5", "summarized"],
  ]) {
    const providers = { anthropic: { url, api: "anthropic", key_env: "AGENT_API_KEY" } };
    const l = await set(t, { chat, providers }, []);
    asked.length = 0;
    await l.pipe("a\n", "--model", `anthropic/${model}`);
    assert.equal(asked[0].body.thinking?.display ?? "summarized", display, model);
    const wanted = display === "titles" || display === "updates";
    assert.equal(/thinking-display/u.test(asked[0].beta ?? ""), wanted, asked[0].beta);
  }
});

/** A lab whose answers go by who asks: the advisor or the chat. */
async function watched(t, advisor, main, watcher) {
  const count = { main: 0, watcher: 0 };
  let l;
  const steps = new Proxy(
    {},
    {
      get: (_, k) => {
        const system = String(l.asked[Number(k)].body.messages[0].content);
        const who = system.startsWith("You watch a coding agent") ? "watcher" : "main";
        return (who === "main" ? main : watcher)(count[who]++);
      },
    },
  );
  l = await set(
    t,
    { models: { advisor: "watcher" }, advisor: { enabled: true, ...advisor } },
    steps,
  );
  l.watching = () =>
    l.asked.filter((a) => String(a.body.messages[0].content).startsWith("You watch a coding"));
  return l;
}
const noted = (...list) => ({
  say: JSON.stringify({ notes: list.map((note) => ({ severity: "concern", note })) }),
});
const later = (step, ms) => ({ ...step, meanwhile: () => new Promise((r) => setTimeout(r, ms)) });

test("the advisor may look at files, and results of older reviews are dropped", async (t) => {
  for (const [evict_stale_results, first] of [
    [true, "[an older result, dropped]"],
    [false, "FILE-WORDS"],
  ]) {
    const look = { calls: [["read", { path: "seen.txt" }]] };
    const l = await watched(
      t,
      { evict_stale_results },
      () => ({ say: "ok" }),
      (n) => (n % 2 === 0 ? look : noted()),
    );
    writeFileSync(join(l.src, "seen.txt"), "FILE-WORDS\n");
    await l.pipe("a\nb\nc\n");
    const asks = l.watching();
    assert.equal(asks.length, 6);
    const offered = asks[0].body.tools.map((x) => x.function.name).sort();
    assert.deepEqual(offered, ["code_grep", "code_search", "read"]);
    const told = asks[4].body.messages.filter((m) => m.role === "tool").map((m) => m.content);
    assert.equal(told.length, 2);
    assert.ok(told[0].includes(first), told[0]);
    assert.match(told[1], /FILE-WORDS/);
  }
});

test("sync_backlog: the chat waits for reviews that are behind, or never", async (t) => {
  const main = (n) => ({ say: `answer-${n}` });
  const waits = await watched(t, { sync_backlog: "1" }, main, (n) =>
    n ? noted() : later(noted("LOOK-AGAIN"), 1500),
  );
  await waits.pipe("a\n");
  const second = waits.asked.filter((a) => !waits.watching().includes(a));
  assert.equal(second.length, 2, "the note woke the chat");
  assert.match(content(second[1].body), /LOOK-AGAIN/);
  const never = await watched(t, { sync_backlog: "off" }, main, (n) =>
    n ? noted() : later(noted("LOOK-AGAIN"), 1500),
  );
  const r = await never.type([
    ["› ", "a\r"],
    ["answer-0", ""],
    ["› ", "b\r", 3],
    ["answer-1", "\x04"],
  ]);
  const chat = never.asked.filter((a) => !never.watching().includes(a));
  assert.match(content(chat[1].body), /LOOK-AGAIN[^]*/, r.out);
});

test("finished thoughts are folded unless expand_thinking", async (t) => {
  for (const expand_thinking of [true, false]) {
    const l = await set(t, { tui: { screen: "fullscreen" }, chat: { expand_thinking } }, [
      { think: "quiet-musing", say: "the answer" },
    ]);
    const r = await l.type([
      ["› ", "go\r"],
      ["tokens", "\x04"],
    ]);
    const left = r.out.slice(r.out.lastIndexOf("\u001b[?1049l"));
    assert.match(left, /the answer/);
    assert.equal(left.includes("quiet-musing"), expand_thinking, JSON.stringify(left));
  }
});

test("bank.debug writes every failure down; no_judge keeps the judge at home", async (t) => {
  const bank = await set(
    t,
    { memory: { kind: "bank" }, bank: { debug: true, embed: "nowhere/none" } },
    [],
  );
  await bank.pipe("/memory add one thing\n/memory add another thing\n");
  const log = readFileSync(join(bank.root, "state", "shared", "memory", "bank.log"), "utf8");
  assert.ok(log.trim().split("\n").length >= 2, log);
  for (const [no_judge, model] of [
    [false, "far/judge"],
    [true, "near/m"],
  ]) {
    const l = await set(t, { find: { verifyModel: "far/judge" }, models: { no_judge } }, [
      // A file named is judged in full at once, which is `verifyModel`'s part.
      { calls: [["find", { query: "where the retry delay grows", path: "net.js" }]] },
      { say: "{}" },
    ]);
    put(l.src, { "net.js": "function backoff(n) {\n  return n; // retry delay grows\n}\n" });
    const out = await l.pipe("go\n", "--model", "near/m");
    for (const q of l.asked)
      console.error(
        no_judge,
        q.body.model,
        JSON.stringify(q.body.messages.at(-1).content).slice(0, 260),
      );
    console.error(out.out);
    const z = await set(
      t,
      {
        find: { verifyModel: "far/judge" },
        models: { no_judge },
        judgment: { attempt_timeout_ms: 0 },
      },
      [{ calls: [["find", { query: "where the retry delay grows" }]] }, { say: "{}" }],
    );
    put(z.src, { "net.js": "function backoff(n) {\n  return n; // retry delay grows\n}\n" });
    const zo = await z.pipe("go\n", "--model", "near/m");
    console.error("WITHOUT LIMIT", z.asked.map((q) => q.body.model).join(" "), zo.out);
    assert.equal(l.asked[1].body.model, model);
  }
});

test("follow_up_mode asks what was typed during an answer one at a time, or as one", async (t) => {
  for (const [follow_up_mode, asked] of [
    ["one-at-a-time", ["b", "d"]],
    ["all", ["b\nd"]],
  ]) {
    const slow = { say: "ONE", meanwhile: () => new Promise((r) => setTimeout(r, 2500)) };
    const l = await set(t, { chat: { follow_up_mode } }, [slow, { say: "TWO" }, { say: "THREE" }]);
    const r = await l.type([
      ["› ", "a\r"],
      ["a", "b\rd\r", 1],
      [asked.length > 1 ? "THREE" : "TWO", "\u0004", 1],
    ]);
    const sent = l.asked.slice(1).map((a) => a.body.messages.at(-1).content);
    assert.deepEqual(sent, asked, r.out);
  }
});

test("interrupt_mode immediate leaves the calls not yet begun for the message", async (t) => {
  for (const [interrupt_mode, second] of [
    ["wait", /LATER/],
    ["immediate", /sent a message meanwhile/],
  ]) {
    const l = await set(t, { chat: { interrupt_mode } }, [
      {
        calls: [
          ["bash", { command: "sleep 1; echo SLEPT" }],
          ["bash", { command: "echo LATER" }],
        ],
      },
      { say: "DONE" },
    ]);
    const r = await l.type([
      ["› ", "a\r"],
      ["sleep 1", "stop that\r"],
      ["DONE", "\u0004", 1],
    ]);
    const results = l.asked[1].body.messages.filter((m) => m.role === "tool");
    assert.match(results[1].content, second, r.out);
    assert.equal(l.asked[1].body.messages.at(-1).content, "stop that");
  }
});

test("a smart stop check asks whether an answer in words stopped short", async (t) => {
  for (const [unexpected_stop_detection, verdict, asks] of [
    ["smart", "yes", 3],
    ["smart", "no", 2],
    ["on", "yes", 1],
  ]) {
    const l = await set(t, { features: { unexpected_stop_detection } }, [
      { say: "I will now edit the file." },
      { say: verdict },
      { say: "DONE" },
    ]);
    await l.pipe("a\n");
    assert.equal(l.asked.length, asks, `${unexpected_stop_detection} ${verdict}`);
  }
  // omp's `mechanical` goes on after an answer with nothing to read.
  const l = await set(t, { features: { unexpected_stop_detection: "mechanical" } }, [
    { say: "" },
    { say: "DONE" },
  ]);
  await l.pipe("a\n");
  assert.equal(l.asked.length, 2);
});

test("a chain may be named by the model's role", async (t) => {
  const config = { modelRoles: { slow: "m" }, retry: { fallbackChains: { slow: ["spare"] } } };
  const l = await set(t, config, [{ status: 500 }, { say: "ONE" }]);
  await l.pipe("a\n");
  assert.equal(l.asked[1].body.model, "spare");
});

test("watch rules may stop only for words, or only for a call", async (t) => {
  const rules = { "src/.agent/config.json": '{"watch":[{"when":"FORBIDDEN","say":"STOP-IT"}]}' };
  const words = { say: "a FORBIDDEN word" };
  const call = { calls: [["bash", { command: "echo FORBIDDEN" }]] };
  for (const [interrupt_mode, bad, stops] of [
    ["always", words, true],
    ["always", call, true],
    ["prose-only", words, true],
    ["prose-only", call, false],
    ["tool-only", words, false],
    ["tool-only", call, true],
  ]) {
    const l = await set(t, { ttsr: { interrupt_mode } }, [bad, { say: "fine" }]);
    put(l.root, rules);
    await l.pipe("a\n");
    const messages = l.asked[1].body.messages;
    const stopped = messages.some((m) => String(m.content).includes("[stopped]"));
    assert.equal(stopped, stops, `${interrupt_mode} ${JSON.stringify(bad).slice(0, 20)}`);
  }
});

test("every thinking budget reaches a Claude model that takes one", async (t) => {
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
  const budgets = { minimal: 1111, xhigh: 2222, max: 3333 };
  const l = await set(
    t,
    {
      providers: { anthropic: { url, api: "anthropic", key_env: "AGENT_API_KEY" } },
      chat: { thinking_budgets: budgets },
    },
    [],
  );
  for (const [level, tokens] of Object.entries(budgets)) {
    await l.pipe("a\n", "--model", "anthropic/claude-3-7", "--think", level);
    assert.equal(asked.at(-1).thinking.budget_tokens, tokens, level);
  }
});

test("a .hex font draws what the built-in letters cannot", async (t) => {
  const compaction = { keep_recent_tokens: 1, method_order: ["snapcompact", "soft"] };
  const row = (code, wide) => `${code}:${(wide ? "FFFF" : "7E").repeat(16)}`;
  const letters = [];
  for (let c = 32; c < 127; c += 1) letters.push(row(c.toString(16).padStart(4, "0"), false));
  letters.push(row("6F22", true), row("5B57", true));
  const distinct = Array.from({ length: 2000 }, (_, k) =>
    [...String(k)].map((d) => "abcdefghij"[d]).join(""),
  ).join(" lorem ");
  const long = `漢字 ${distinct}`;
  const l = await set(t, { compaction }, [{ say: long }, { say: "b" }, { say: "c" }]);
  const font = join(l.root, "face.hex");
  writeFileSync(font, `${letters.join("\n")}\n`);
  const at = join(l.root, "config", "config.json");
  const config = JSON.parse(readFileSync(at, "utf8"));
  writeFileSync(at, JSON.stringify({ ...config, snapcompact: { font } }));
  const r = await l.pipe("one\ntwo\n/compact\nthree\n");
  assert.match(r.out, /summed up by snapcompact/, r.out);
  // Cells of 16 dots, 68 to a row.
  const [picture] = pictured(l.asked[2].body);
  assert.ok(picture, r.out.slice(-600));
  assert.equal(picture.size[0], 1088);
});

test("an eval cell has judge(), answered by the judge role", async (t) => {
  const code = `print((await judge({"title": "crash"}, {"real": {"type": "bool", "instructions": "a bug?"}}))["real"]["bool"] + 1)`;
  const l = await set(t, { modelRoles: { judge: "weigher" } }, [
    { calls: [["eval", { language: "py", code }]] },
    { say: 'Sure: {"real": {"bool": 0.5}}' },
    { say: "DONE" },
  ]);
  await l.pipe("a\n", "--approve", "never");
  assert.equal(l.asked[1].body.model, "weigher");
  assert.match(l.asked[2].body.messages.at(-1).content, /1\.5/, content(l.asked[2].body));
});

test("chat.think auto: the judge says how hard, capped by autoThinkingMaxEffort", async (t) => {
  for (const [cap, sent] of [
    [undefined, "xhigh"],
    ["max", "max"],
  ]) {
    const l = await set(
      t,
      {
        models: { judge: "weigher" },
        chat: { think: "auto" },
        providers: { autoThinkingMaxEffort: cap },
      },
      [{ say: '{"effort":"max"}' }, { say: "ok" }],
    );
    await l.pipe("a hard one\n", "--approve", "never");
    assert.deepEqual(
      l.asked.map((a) => a.body.model),
      ["weigher", "m"],
    );
    assert.equal(l.asked[1].body.reasoning_effort, sent);
  }
});

test("display.advisorCollapsedLines cuts a long note, and 0 keeps all of it", async (t) => {
  const note = JSON.stringify({ notes: [{ severity: "nit", note: "ONE\nTWO\nTHREE" }] });
  for (const [advisorCollapsedLines, shown, hidden] of [
    [1, /advisor, nit: ONE[^]*2 more lines/, /THREE/],
    [0, /ONE[^]*TWO[^]*THREE/, /more lines/],
  ]) {
    const l = await set(
      t,
      { advisor: { enabled: true, model: "watcher" }, display: { advisorCollapsedLines } },
      [{ say: "DONE" }, { say: note }],
    );
    const r = await l.pipe("a\n");
    assert.match(r.out, shown);
    assert.doesNotMatch(r.out, hidden);
  }
});
