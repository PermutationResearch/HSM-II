// Provider routing and reported usage only. No answer is ever replayed.
import assert from "node:assert/strict";
import { once } from "node:events";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import test from "node:test";
import { lab } from "./chat-bench.mjs";
import { speak } from "./speakers.mjs";

function configure(
  l,
  { api = "chat", url = l.url, provider = "openai", retention = "short" } = {},
) {
  mkdirSync(l.env.AGENT_CONFIG, { recursive: true });
  writeFileSync(
    join(l.env.AGENT_CONFIG, "config.json"),
    JSON.stringify({
      providers: {
        [provider]: { api, url, key_env: "AGENT_API_KEY" },
        cacheWarming: "off",
        cacheRetention: retention,
      },
    }),
  );
  const { AGENT_CONFIG, AGENT_STATE, CODE_INDEX_DB, PATH, TMPDIR } = l.env;
  for (const name of Object.keys(l.env)) delete l.env[name];
  Object.assign(l.env, {
    AGENT_CONFIG,
    AGENT_STATE,
    CODE_INDEX_DB,
    PATH,
    TMPDIR,
    HOME: l.root,
    GIT_CONFIG_GLOBAL: "/dev/null",
    GIT_CONFIG_NOSYSTEM: "1",
    AGENT_KEYCHAIN: "/usr/bin/false",
    OMP_BIN: "/usr/bin/false",
    OPENAI_BASE_URL: url,
    OLLAMA_HOST: "127.0.0.1:9",
    AGENT_API_KEY: "fixture-only",
    BLOOD_INFERENCE_CACHE: "1",
  });
}

function tokens(l) {
  return readFileSync(join(l.env.AGENT_STATE, l.state()[0], "tokens"), "utf8")
    .trim()
    .split(" ")
    .map(Number);
}

// A hit requires the same provider key and the actual same prefix.
function fixtureReplies(count) {
  const prefixes = new Map();
  return Array.from({ length: count }, () => (body) => {
    const key = body.prompt_cache_key;
    const prefix = JSON.stringify([body.model, body.messages[0], body.tools]);
    const hit = !!key && prefixes.get(key) === prefix;
    if (key) prefixes.set(key, prefix);
    return { say: hit ? "NEXT_REPLY" : "FRESH_REPLY", cached: hit ? 60 : 0 };
  });
}

test("OpenAI Chat reuses a scoped routing key, keeps the suffix and accounts for reported hits", async (t) => {
  const l = await lab(t, fixtureReplies(3));
  configure(l);
  const r = await l.pipe("first question\nnext question\n", "--model", "openai/m");
  assert.equal(r.code, 0, r.err);
  assert.equal(l.asked.length, 2);
  const [a, b] = l.asked.map((x) => x.body);
  assert.match(a.prompt_cache_key, /^blood-[0-9a-f]{40}$/);
  assert.equal(a.prompt_cache_key, b.prompt_cache_key);
  assert.match(JSON.stringify(b.messages.at(-1)), /next question/);
  assert.match(r.out, /FRESH_REPLY[\s\S]*NEXT_REPLY/);
  assert.deepEqual(tokens(l).slice(0, 3), [200, 14, 60]);
  const another = await l.pipe("first question\n", "--model", "openai/m");
  assert.equal(another.code, 0, another.err);
  assert.match(l.asked[2].body.prompt_cache_key, /^blood-[0-9a-f]{40}$/);
  assert.notEqual(l.asked[2].body.prompt_cache_key, a.prompt_cache_key);
});

test("OpenAI Responses passes the key and records the server's cached token count", async (t) => {
  const l = await lab(t, []);
  const seen = [];
  const server = createServer(async (req, res) => {
    if (req.url.endsWith("/models")) return res.end(JSON.stringify({ data: [{ id: "m" }] }));
    const body = JSON.parse((await req.setEncoding("utf8").toArray()).join(""));
    seen.push(body);
    res.writeHead(200, { "content-type": "text/event-stream" });
    res.end(speak.responses({ say: "OK" }, seen.length, true));
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => {
    server.closeAllConnections();
    server.close();
  });
  configure(l, { api: "responses", url: "http://127.0.0.1:" + server.address().port + "/v1" });
  const result = await l.pipe("question\n", "--model", "openai/m");
  assert.equal(result.code, 0, result.err);
  assert.equal(seen.length, 1);
  assert.match(seen[0].prompt_cache_key, /^blood-[0-9a-f]{40}$/);
  assert.deepEqual(tokens(l).slice(0, 3), [100, 7, 60]);
});

test("cache hints respect opt-in, provider, retention, isolated mode and explicit key", async (t) => {
  const l = await lab(t, []);
  for (const scenario of ["default", "other", "none", "isolated", "explicit"]) {
    const provider = scenario === "other" ? "other" : "openai";
    configure(l, { provider, retention: scenario === "none" ? "none" : "short" });
    if (scenario === "default") delete l.env.BLOOD_INFERENCE_CACHE;
    if (scenario === "isolated") l.env.AGENT_PROJECT_MODE = "isolated";
    const flags = scenario === "explicit" ? ["--prompt-cache-key", "fixture-key"] : [];
    const before = l.asked.length;
    const r = await l.pipe("question\n", "--model", provider + "/m", ...flags);
    assert.equal(r.code, 0, r.err);
    assert.equal(l.asked.length, before + 1);
    assert.equal(
      l.asked.at(-1).body.prompt_cache_key,
      scenario === "explicit" ? "fixture-key" : undefined,
      scenario,
    );
  }
});

// This compares routing overhead and accounting on one binary. A deterministic
// stand-in counts 60 cached input tokens when the key AND prefix match. Its
// local wall time does not predict a real provider's generation speed or cost.
test("paired benchmark of the same four-turn loopback conversation with and without cache hints", async (t) => {
  const questions = ["one", "two", "three", "four"];
  for (const enabled of [false, true]) {
    const l = await lab(t, fixtureReplies(questions.length));
    configure(l);
    if (!enabled) delete l.env.BLOOD_INFERENCE_CACHE;
    const start = performance.now();
    const result = await l.pipe(questions.join("\n") + "\n", "--model", "openai/m");
    const elapsed = performance.now() - start;
    assert.equal(result.code, 0, result.err);
    assert.equal(l.asked.length, questions.length);
    for (const [i, request] of l.asked.entries()) {
      assert.ok(JSON.stringify(request.body.messages.at(-1)).includes(questions[i]));
    }
    const [input, output, cached] = tokens(l);
    t.diagnostic(
      JSON.stringify({
        fixture: "OpenAI Chat loopback",
        enabled,
        requests: l.asked.length,
        input,
        output,
        simulatedCached: cached,
        simulatedFresh: input - cached,
        localWallMs: Math.round(elapsed),
      }),
    );
    assert.deepEqual([input, output, cached], [400, 28, enabled ? 180 : 0]);
  }
});

test("pinning shares only reviewed input, validates routing scope and clears on unpin", async (t) => {
  const l = await lab(t, []);
  const key = "hsm-" + "d".repeat(40);
  const helper = join(l.root, "test-reader");
  writeFileSync(helper, "#!/bin/sh\necho REVIEWED_PASSAGE\n", { mode: 0o700 });
  for (const [scenario, change] of [
    ["match", {}],
    ["project", { HSM_PROJECT_ROOT: l.root }],
    ["model", { HSM_PROJECT_MODEL: "other/m" }],
    ["url", { HSM_PROJECT_ENDPOINT: "http://127.0.0.1:9" }],
    ["malformed", { HSM_PROJECT_CACHE_KEY: "hsm-bad" }],
  ]) {
    configure(l);
    delete l.env.BLOOD_INFERENCE_CACHE;
    Object.assign(l.env, {
      BLOOD_KNOWLEDGE_BIN: helper,
      BLOOD_KNOWLEDGE_URL: "http://127.0.0.1:9/fixture",
      HSM_PROJECT_MODEL: "openai/m",
      HSM_PROJECT_ENDPOINT: l.url,
      HSM_PROJECT_ROOT: l.src,
      HSM_PROJECT_CACHE_KEY: key,
      ...change,
    });
    const i = l.asked.length;
    const result = await l.pipe(
      "/knowledge pin /guide/test\nquestion one\nquestion two\n/knowledge unpin\nquestion three\n",
      "--model",
      "openai/m",
    );
    assert.equal(result.code, 0, result.err);
    assert.equal(l.asked.length - i, 3);
    const [a, b, c] = l.asked.slice(i).map((entry) => entry.body);
    assert.equal(a.messages[1].role, "user");
    assert.match(a.messages[1].content, /REVIEWED_PASSAGE/);
    assert.match(JSON.stringify(a.messages.at(-1)), /question one/);
    assert.deepEqual(a.messages[1], b.messages[1]);
    assert.equal(b.prompt_cache_key, a.prompt_cache_key);
    assert.equal(a.prompt_cache_key === key, scenario === "match", scenario);
    assert.match(JSON.stringify(b.messages.at(-1)), /question two/);
    assert.doesNotMatch(JSON.stringify(c), /REVIEWED_PASSAGE/);
    assert.equal(c.prompt_cache_key, undefined);
  }
});
