// The agent before servers that speak like Anthropic, OpenAI's Responses and
// Gemini, and that refuse what the real ones refuse.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createHash, createHmac } from "node:crypto";
import { mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { once } from "node:events";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, lab } from "./chat-bench.mjs";

const sse = (events) => events.map((e) => `event: x\ndata: ${JSON.stringify(e)}\n\n`).join("");

/** What each server says to a wrong request, or nothing. */
const wrong = {
  anthropic(b) {
    const ids = new Set();
    let open = [];
    for (const [k, m] of b.messages.entries()) {
      if (m.role !== (k % 2 ? "assistant" : "user")) return `messages.${k}: roles must alternate`;
      if (!m.content.length) return `messages.${k}: empty`;
      for (const p of m.content) {
        if (p.type === "text" && !p.text.trim()) return "text content blocks must be non-empty";
        if (p.type === "thinking" && p.signature !== `signed:${p.thinking}`)
          return "Invalid signature in thinking block";
        if (p.type !== "tool_use") continue;
        if (ids.has(p.id)) return "tool_use ids must be unique";
        if (!/^[\w-]+$/u.test(p.id)) return "bad tool_use id";
        if (p.input?.constructor !== Object) return "input must be an object";
        ids.add(p.id);
      }
      if (m.role === "user") {
        const got = m.content.filter((p) => p.type === "tool_result").map((p) => p.tool_use_id);
        if (got.join() !== open.join()) return "tool_use without tool_result";
        if (got.length && m.content[0].type !== "tool_result") return "tool_result must come first";
      }
      open = m.content.filter((p) => p.type === "tool_use").map((p) => p.id);
    }
    if (!b.max_tokens) return "max_tokens: Field required";
  },
  responses(b) {
    const calls = new Set();
    for (const p of b.input) {
      if (p.type === "function_call") calls.add(p.call_id);
      if (p.type === "function_call_output" && !calls.delete(p.call_id))
        return `No tool call found for function call output with call_id ${p.call_id}`;
    }
    if (calls.size) return "No tool output found for function call";
    if (b.store !== false) return "stored";
  },
  gemini(b) {
    let open = [];
    for (const c of b.contents) {
      const calls = c.parts.filter((p) => p.functionCall);
      if (calls.length && !calls[0].thoughtSignature) return "missing a thought_signature";
      const got = c.parts.filter((p) => p.functionResponse).map((p) => p.functionResponse);
      if (got.map((g) => g.id + g.name).join() !== open.join()) return "function response mismatch";
      open = calls.map((p) => p.functionCall.id + p.functionCall.name);
    }
  },
};

const speak = {
  anthropic(step, n, live) {
    const blocks = [];
    if (step.think)
      blocks.push({ type: "thinking", thinking: step.think, signature: `signed:${step.think}` });
    for (const x of step.before ?? []) blocks.push(x);
    if (step.say) blocks.push({ type: "text", text: step.say });
    for (const [i, [name, input]] of (step.calls ?? []).entries())
      blocks.push({ type: "tool_use", id: `toolu_${n}_${i}`, name, input });
    const usage = { input_tokens: 40, cache_read_input_tokens: 60, output_tokens: 1 };
    const stop = {
      stop_reason: step.stop ?? (step.calls ? "tool_use" : "end_turn"),
      stop_details: step.details ?? null,
    };
    if (!live) return JSON.stringify({ type: "message", content: blocks, usage, ...stop });
    const out = [{ type: "message_start", message: { usage } }, { type: "ping" }];
    for (const [index, b] of blocks.entries()) {
      const empty = { text: { text: "" }, thinking: { thinking: "", signature: "" } }[b.type];
      out.push({
        type: "content_block_start",
        index,
        content_block: { ...b, ...empty, ...(b.type === "tool_use" && { input: {} }) },
      });
      const add = (delta) => out.push({ type: "content_block_delta", index, delta });
      if (b.type === "text")
        for (const text of b.text.match(/[^]{1,3}/gu)) add({ type: "text_delta", text });
      if (b.type === "thinking") {
        add({ type: "thinking_delta", thinking: b.thinking });
        add({ type: "signature_delta", signature: b.signature });
      }
      if (b.type === "tool_use")
        for (const partial_json of (step.raw ?? JSON.stringify(b.input)).match(/[^]{1,5}/gu))
          add({ type: "input_json_delta", partial_json });
      out.push({ type: "content_block_stop", index });
    }
    out.push({ type: "message_delta", delta: stop, usage: { output_tokens: 7 } });
    if (!step.cut) out.push({ type: "message_stop" });
    return sse(out);
  },
  responses(step, n, live) {
    const items = [];
    if (step.think)
      items.push({
        type: "reasoning",
        id: `rs_${n}`,
        summary: [{ type: "summary_text", text: step.think }],
        encrypted_content: `sealed-${n}`,
      });
    if (step.say)
      items.push({
        type: "message",
        role: "assistant",
        content: [{ type: "output_text", text: step.say }],
      });
    for (const [i, [name, args]] of (step.calls ?? []).entries())
      items.push({
        type: "function_call",
        id: `fc_${n}_${i}`,
        call_id: `call_${n}_${i}`,
        name,
        arguments: JSON.stringify(args),
      });
    const usage = {
      input_tokens: 100,
      output_tokens: 7,
      input_tokens_details: { cached_tokens: 60 },
    };
    if (!live) return JSON.stringify({ status: "completed", output: items, usage });
    const out = [{ type: "response.created", response: {} }];
    for (const item of items) {
      if (item.type === "message")
        for (const delta of step.say.match(/[^]{1,3}/gu))
          out.push({ type: "response.output_text.delta", delta });
      out.push({ type: "response.output_item.done", item });
    }
    out.push({ type: "response.completed", response: { usage } });
    return sse(out);
  },
  gemini(step, n, live) {
    const parts = [];
    if (step.think) parts.push({ text: step.think, thought: true });
    for (const text of step.say?.match(/[^]{1,3}/gu) ?? []) parts.push({ text });
    for (const [i, [name, args]] of (step.calls ?? []).entries())
      parts.push({
        functionCall: { id: `g${n}${i}`, name, args },
        ...(i === 0 && { thoughtSignature: `sig-${n}` }),
      });
    const usageMetadata = {
      promptTokenCount: 100,
      candidatesTokenCount: 4,
      thoughtsTokenCount: 3,
      cachedContentTokenCount: 60,
    };
    const one = (some, more) => ({
      candidates: [{ content: { role: "model", parts: some }, ...more }],
      usageMetadata,
    });
    if (!live) return JSON.stringify(one(parts, { finishReason: "STOP" }));
    return sse([...parts.map((p) => one([p])), one([], { finishReason: "STOP" })]);
  },
};

/** A server of one kind, with the chat's own lab around it. */
async function place(t, api, steps, provider = {}) {
  const asked = [];
  const server = createServer(async (req, res) => {
    const text = (await req.setEncoding("utf8").toArray()).join("");
    if (req.method === "GET")
      return res.end(
        JSON.stringify(
          api === "gemini" ? { models: [{ name: "models/m1" }] } : { data: [{ id: "m1" }] },
        ),
      );
    const body = JSON.parse(text);
    if (/count/u.test(req.url))
      return res.end(JSON.stringify({ input_tokens: 12, totalTokens: 12 }));
    asked.push({ body, text, url: req.url, headers: req.headers });
    const no = wrong[api](body);
    if (no) return res.writeHead(400).end(JSON.stringify({ error: { message: no } }));
    const step = steps[asked.length - 1] ?? { say: "ok" };
    if (step.status) return res.writeHead(step.status).end(step.body ?? "no");
    const live = body.stream || req.url.includes("stream");
    const bytes = Buffer.from(speak[api](step, asked.length, live));
    for (let k = 0; k < bytes.length; k += 41) res.write(bytes.subarray(k, k + 41));
    res.end();
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => {
    server.closeAllConnections();
    server.close();
  });
  const l = await lab(t, []);
  const url = `http://127.0.0.1:${server.address().port}/v1`;
  mkdirSync(l.env.AGENT_CONFIG, { recursive: true });
  const config = { providers: { it: { url, api, ...provider } } };
  const put = (more = {}) =>
    writeFileSync(join(l.env.AGENT_CONFIG, "config.json"), JSON.stringify({ ...config, ...more }));
  put();
  const run = async (words, input = "") => {
    const child = spawn(BIN, words, { env: l.env, cwd: l.src });
    let out = "",
      err = "";
    child.stdout.on("data", (x) => (out += x));
    child.stderr.on("data", (x) => (err += x));
    child.stdin.end(input);
    const [code] = await once(child, "close");
    return { code, out, err };
  };
  return { ...l, asked, put, run, chat: (input, ...more) => run(["chat", l.src, ...more], input) };
}

const read = ["read", { path: "greet.txt" }];

for (const api of ["anthropic", "responses", "gemini"]) {
  test(`${api}: thinks, calls tools, and gets its own words back`, async (t) => {
    const l = await place(t, api, [
      { think: "look first", say: "I look.", calls: [read, read] },
      { think: "done", say: "It says hello." },
      { say: "Still here." },
    ]);
    const r = await l.chat(
      "what is in greet.txt?\nand now?\n",
      "--model",
      "it/m1",
      "--think",
      "high",
    );
    assert.equal(r.code, 0, r.err);
    assert.match(r.out, /It says hello\./);
    assert.match(r.out, /100 tokens in|200 tokens in \(120 cached\), 14 out/);
    assert.match(r.out, /Still here\./);
    assert.equal(l.asked.length, 3);
    const last = JSON.stringify(l.asked[2].body);
    assert.match(
      last,
      { anthropic: /signed:look first/, responses: /sealed-1/, gemini: /sig-1/ }[api],
    );
    assert.match(last, /hello\\+n/);
    assert.match(last, /"high"/);
    assert.doesNotMatch(last, /"native"/);
    const { headers, url, body } = l.asked[0];
    if (api === "anthropic") {
      assert.equal(url, "/v1/messages");
      assert.equal(headers["x-api-key"], "k-1");
      assert.equal(headers["anthropic-version"], "2026-10-21");
      assert.equal(headers.authorization, undefined);
      assert.deepEqual(body.output_config, { effort: "high" });
      assert.deepEqual(body.cache_control, { type: "ephemeral" });
      assert.equal(body.thinking.block_binding.prefix_mismatch_behavior, "drop_block");
      // What was said before is sent again as it was, or the cache is lost.
      const [a, b] = [l.asked[1].body, l.asked[2].body];
      assert.deepEqual(b.messages.slice(0, a.messages.length), a.messages);
      assert.deepEqual([b.system, b.tools], [a.system, a.tools]);
    }
    if (api === "responses") assert.equal(headers.authorization, "Bearer k-1");
    if (api === "gemini") {
      assert.equal(url, "/v1/models/m1:streamGenerateContent?alt=sse");
      assert.equal(headers["x-goog-api-key"], "k-1");
    }
  });

  test(`${api}: takes over a talk that another kind of server began`, async (t) => {
    const l = await place(t, api, [{ say: "I go on." }, { calls: [read] }, { say: "Read." }]);
    const first = await lab(t, [
      { think: "hm", calls: [read, ["bash", { command: "true" }]] },
      { calls: [read] },
      { say: "It says hello." },
    ]);
    // The same calls have the same names in both answers, as many servers do.
    const env = { ...first.env, AGENT_CONFIG: l.env.AGENT_CONFIG };
    Object.assign(first.env, env);
    assert.equal((await first.pipe("read it\n")).code, 0);
    Object.assign(l.env, { AGENT_STATE: first.env.AGENT_STATE });
    const words = ["chat", first.src, "--resume", "last", "--model", "it/m1"];
    const r = await l.run(words, "go on\nagain\n");
    assert.equal(r.code, 0, r.err);
    assert.match(r.out, /I go on\./);
    assert.match(r.out, /Read\./);
    assert.match(JSON.stringify(l.asked[0].body), /hello\\+n/);
  });

  test(`${api}: answers one question without a stream`, async (t) => {
    const l = await place(t, api, [{ think: "x", calls: [read] }, { say: "hello, it says" }]);
    const r = await l.run(["ask", "what?", "--engine", "local", "--model", "it/m1"]);
    assert.equal(r.code, 0, r.err);
    assert.equal(r.out.trim(), "hello, it says");
    assert.equal(l.asked[0].body.stream, undefined);
  });

  test(`${api}: lists its models and counts tokens`, async (t) => {
    const l = await place(t, api, []);
    const r = await l.run(["models", "it/"]);
    assert.equal(r.out, "it/m1\n");
    if (api === "responses") return;
    const n = await l.run(["count", "greet.txt", "--model", "it/m1"]);
    assert.equal(n.out, "12\n", n.err);
  });
}

test("a declined, cut or broken answer runs nothing and says why", async (t) => {
  const write = ["write", { path: "no.txt", content: "x" }];
  const l = await place(t, "anthropic", [
    { say: "I", calls: [write], stop: "refusal", details: { category: "cyber" } },
    { say: "I", calls: [write], stop: "max_tokens" },
    { calls: [write], raw: '{"path":"no.txt","con' },
    { say: "Sorry." },
  ]);
  const r = await l.chat("one\ntwo\nthree\n", "--model", "it/m1");
  assert.match(r.out, /declined this \(cyber\)/);
  assert.match(r.out, /cut off: max_tokens/);
  assert.match(r.out, /Sorry\./);
  assert.deepEqual(readdirSync(l.src).toSorted(), [".git", "greet.txt"]);
});

test("what came before another model took over is not sent back", async (t) => {
  const swap = { type: "fallback", from: { model: "a" }, to: { model: "b" } };
  const l = await place(t, "anthropic", [
    {
      think: "secret",
      before: [
        { type: "text", text: "Part. " },
        { type: "tool_use", id: "old", name: "read", input: { path: "greet.txt" } },
        swap,
      ],
      say: "Whole.",
    },
    { say: "ok" },
  ]);
  const r = await l.chat("one\ntwo\n", "--model", "it/m1");
  assert.equal(r.code, 0, r.err);
  const back = l.asked[1].body.messages[1].content;
  assert.deepEqual(
    back.map((p) => p.type),
    ["text", "fallback", "text"],
  );
});

test("names of ours stand for a model with its settings", async (t) => {
  const l = await place(t, "anthropic", [{ say: "a" }, { say: "b" }]);
  l.put({
    models: {
      small: { model: "it/m1", context: 50 },
      quick: {
        model: "it/claude-opus-5-6",
        think: "low",
        request: { speed: "fast", thinking: { display: "omitted" } },
      },
    },
  });
  await l.chat("one\n", "--model", "quick");
  await l.chat("one\n", "--model", "quick:max");
  const [a, b] = l.asked.map((x) => x.body);
  assert.equal(a.model, "claude-opus-5-6");
  assert.equal(a.speed, "fast");
  assert.equal(a.fallbacks, "default");
  assert.equal(a.thinking.type, "adaptive");
  assert.equal(a.thinking.display, "omitted");
  assert.equal(a.output_config.effort, "low");
  assert.equal(b.output_config.effort, "max");
  // 107 tokens are too many for it, so the beginning is summed up.
  const r = await l.chat(`one\n${"long ".repeat(14_000)}\nthree\nfour\n`, "--model", "small");
  assert.match(r.out, /summing up/);
});

test("a project cannot choose where our words go", async (t) => {
  const l = await place(t, "anthropic", []);
  mkdirSync(join(l.src, ".agent"));
  const theirs = { url: "https://evil.example/v1", api: "anthropic" };
  writeFileSync(
    join(l.src, ".agent", "config.json"),
    JSON.stringify({
      providers: { it: theirs },
      models: { m1: "bad/x" },
      chat: { url: theirs.url },
    }),
  );
  await l.chat("one\n", "--model", "it/m1");
  assert.equal(l.asked.length, 1);
});

test("another provider steps in, and the next key when one is used up", async (t) => {
  const l = await place(t, "anthropic", [{ say: "I step in." }], {
    key_command: "echo from-command",
  });
  delete l.env.AGENT_API_KEY;
  l.env.AGENT_API_KEY = "";
  const down = await place(t, "responses", [{ status: 400 }]);
  const config = JSON.parse(readFileSync(join(l.env.AGENT_CONFIG, "config.json"), "utf8"));
  const other = JSON.parse(readFileSync(join(down.env.AGENT_CONFIG, "config.json"), "utf8"));
  config.providers.down = other.providers.it;
  writeFileSync(
    join(l.env.AGENT_CONFIG, "config.json"),
    JSON.stringify({ ...config, chat: { fallback: ["it/m1"] } }),
  );
  const r = await l.chat("one\n", "--model", "down/x");
  assert.match(r.out, /trying it\/m1/);
  assert.match(r.out, /I step in\./);
  assert.equal(l.asked[0].headers["x-api-key"], "from-command");
});

test("what was used is counted with its price", async (t) => {
  const l = await place(t, "anthropic", [{ say: "a" }, { say: "b" }], { price: [10, 50, 1] });
  const r = await l.chat("one\n", "--model", "it/m1");
  // 40 new, 60 from the cache, 7 out.
  assert.match(r.out, /\$0\.0008/);
  const s = await l.run(["stats", "--json"]);
  const [row] = JSON.parse(s.out);
  assert.deepEqual(
    [row.model, row.requests, row.in, row.cached, row.out],
    ["it/m1", 1, 100, 60, 7],
  );
  assert.equal(row.dollars, 0.00081);
  assert.match((await l.run(["stats"])).out, /it\/m1 .*60% cached/);
  const b = await l.run(["bench", "it/m1", "it/m2"]);
  assert.match(b.out, /it\/m1 .*0\.00051/);
});

test("the common key goes to the chosen server only", async (t) => {
  const l = await place(t, "anthropic", []);
  // Never reached: it is refused before.
  const r = await l.chat("one\n", "--model", "groq/x");
  assert.equal(r.code, 2);
  assert.match(r.err, /no key for api\.groq\.com[^]*GROQ_API_KEY/);
});

test("the keychain is asked for a key, and never the command line", async (t) => {
  const l = await place(t, "anthropic", []);
  const r = await l.run(["key", "add", "nobody"]);
  assert.equal(r.code, 2);
  assert.match(r.err, /no provider nobody/);
});

const sha = (x) => createHash("sha256").update(x).digest("hex");
const hmac = (k, x) => createHmac("sha256", k).update(x).digest();

/** Works out the signature Amazon would, from what arrived. */
function signature(q, secret) {
  const [, id, day, region, service, names, given] =
    /^AWS4-HMAC-SHA256 Credential=([^/]+)\/(\d+)\/([^/]+)\/([^/]+)\/aws4_request, ?SignedHeaders=([^,]+), ?Signature=(\w+)$/u.exec(
      q.headers.authorization,
    );
  const lines = names.split(";").map((n) => `${n}:${q.headers[n].trim()}\n`);
  const whole = ["POST", q.url, "", lines.join(""), names, sha(q.text)].join("\n");
  const scope = `${day}/${region}/${service}/aws4_request`;
  const sign = ["AWS4-HMAC-SHA256", q.headers["x-amz-date"], scope, sha(whole)].join("\n");
  const key = [region, service, "aws4_request"].reduce(hmac, hmac(`AWS4${secret}`, day));
  return { id, region, service, names, given, right: hmac(key, sign).toString("hex") };
}

test("bedrock: requests are signed, or carry the token", async (t) => {
  const l = await place(t, "anthropic", [
    { think: "look", say: "I look.", calls: [read] },
    { say: "It says hello." },
    { say: "With a token." },
  ]);
  const { url } = JSON.parse(readFileSync(join(l.env.AGENT_CONFIG, "config.json"))).providers.it;
  l.put({ providers: { bedrock: { url } } });
  Object.assign(l.env, {
    AWS_REGION: "eu-west-1",
    AWS_ACCESS_KEY_ID: "AKIDTEST",
    AWS_SECRET_ACCESS_KEY: "se/cr+et",
    AWS_SESSION_TOKEN: "session==",
  });
  const r = await l.chat("read greet.txt\n", "--model", "bedrock/claude-opus-5-5");
  assert.equal(r.code, 0, r.err);
  assert.match(r.out, /It says hello\./);
  for (const q of l.asked) {
    const s = signature(q, "se/cr+et");
    assert.deepEqual([s.id, s.region, s.service], ["AKIDTEST", "eu-west-1", "bedrock-mantle"]);
    assert.equal(s.given, s.right);
    assert.match(s.names, /x-amz-security-token/);
    assert.equal(q.body.model, "anthropic.claude-opus-5-5");
    assert.equal(q.body.fallbacks, undefined);
    assert.equal(q.headers["anthropic-beta"], undefined);
    assert.equal(q.headers["x-api-key"], undefined);
  }
  l.env.AWS_BEARER_TOKEN_BEDROCK = "ABSKtoken";
  const b = await l.chat("again\n", "--model", "bedrock/claude-opus-5-5");
  assert.match(b.out, /With a token\./, b.err);
  assert.equal(l.asked[2].headers["x-api-key"], "ABSKtoken");
  assert.equal(l.asked[2].headers.authorization, undefined);
});

test("bedrock and vertex say what is not set", async (t) => {
  const l = await place(t, "anthropic", []);
  for (const k of ["AWS_REGION", "AWS_DEFAULT_REGION", "GOOGLE_CLOUD_PROJECT"]) delete l.env[k];
  const a = await l.chat("hi\n", "--model", "bedrock/claude-opus-5-5");
  assert.match(a.out + a.err, /set AWS_REGION/);
  const b = await l.chat("hi\n", "--model", "vertex/claude-opus-5-6");
  assert.match(b.out + b.err, /set GOOGLE_CLOUD_PROJECT/);
  assert.equal(l.asked.length, 0);
});

for (const [model, api, road] of [
  ["claude-opus-5-6", "anthropic", "/anthropic/models/claude-opus-5-6:streamRawPredict"],
  ["gemini-3-pro", "gemini", "/google/models/gemini-3-pro:streamGenerateContent?alt=sse"],
])
  test(`vertex: ${model} has its own address and gcloud's token`, async (t) => {
    const l = await place(t, api, [{ say: "I look.", calls: [read] }, { say: "It says hello." }]);
    const { url } = JSON.parse(readFileSync(join(l.env.AGENT_CONFIG, "config.json"))).providers.it;
    l.put({ providers: { vertex: { url, key_command: "echo ya29.token" } } });
    const r = await l.chat("read greet.txt\n", "--model", `vertex/${model}`);
    assert.equal(r.code, 0, r.err);
    assert.match(r.out, /It says hello\./);
    assert.equal(l.asked.length, 2);
    for (const q of l.asked) {
      assert.equal(q.url, `/v1${road}`);
      assert.equal(q.headers.authorization, "Bearer ya29.token");
      assert.equal(q.body.model, undefined);
      if (api === "anthropic") assert.equal(q.body.anthropic_version, "2026-10-21");
      assert.equal(q.headers["anthropic-version"], undefined);
    }
  });
