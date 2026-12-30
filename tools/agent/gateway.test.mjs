// The gateway, asked in three forms, before servers that speak in four.
import assert from "node:assert/strict";
import { execFile, execFileSync, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { createServer, request } from "node:http";
import { once } from "node:events";
import { connect } from "node:net";
import { join } from "node:path";
import { gzipSync } from "node:zlib";
import { test } from "node:test";
import { promisify } from "node:util";
import { BIN, lab } from "./chat-bench.mjs";
import { speak, sse, wrong } from "./speakers.mjs";

const plain = {
  chat(step, n, live) {
    const calls = step.calls?.map(([name, args], index) => ({
      index,
      id: `c${n}-${index}`,
      type: "function",
      function: { name, arguments: JSON.stringify(args) },
    }));
    const usage = { prompt_tokens: 100, completion_tokens: 7, prompt_cache_hit_tokens: 60 };
    const message = { role: "assistant", content: step.say ?? "", tool_calls: calls };
    if (!live) return JSON.stringify({ choices: [{ message, finish_reason: "stop" }], usage });
    const send = (delta) => `data: ${JSON.stringify({ choices: [{ index: 0, delta }] })}\n\n`;
    const say = (step.say?.match(/[^]{1,3}/gu) ?? []).map((content) => send({ content }));
    const end = `data: ${JSON.stringify({ choices: [], usage })}\n\ndata: [DONE]\n\n`;
    return [...say, calls ? send({ tool_calls: calls }) : "", end].join("");
  },
};

/** Servers named after what they speak, and a gateway before them. */
/** Without the models this computer may serve itself. */
const ours = (checks) => checks.filter((c) => !["ollama", "vllm"].includes(c.provider));

async function gate(t, steps, { words = [], config = {}, keys = {} } = {}) {
  const l = await lab(t, []);
  const asked = [];
  const providers = {};
  for (const api of ["anthropic", "responses", "gemini", "chat"]) {
    const server = createServer(async (req, res) => {
      const raw = Buffer.concat(await req.toArray());
      const q = { api, url: req.url, method: req.method, headers: req.headers, raw };
      if (/\/models(\?|$)/u.test(req.url))
        return res.end(
          JSON.stringify(
            api === "gemini" ? { models: [{ name: "models/m1" }] } : { data: [{ id: "m1" }] },
          ),
        );
      asked.push(q);
      if (raw.length && /json/u.test(req.headers["content-type"] ?? "")) q.body = JSON.parse(raw);
      const step = steps[asked.length - 1] ?? { say: "ok" };
      if (step.status)
        return res.writeHead(step.status, step.heads).end(step.body ?? '{"error":"no"}');
      if (step.raw) return res.writeHead(200, { "content-type": step.kind }).end(step.raw);
      const no = wrong[api]?.(q.body);
      if (no) return res.writeHead(400).end(JSON.stringify({ error: { message: no } }));
      const live = q.body.stream || req.url.includes("stream");
      res.writeHead(200, { "content-type": live ? "text/event-stream" : "application/json" });
      const bytes = Buffer.from((speak[api] ?? plain[api])(step, asked.length, live));
      for (let k = 0; k < bytes.length; k += 41) res.write(bytes.subarray(k, k + 41));
      res.end();
    }).listen(0, "127.0.0.1");
    await once(server, "listening");
    t.after(() => {
      server.closeAllConnections();
      server.close();
    });
    const url = `http://127.0.0.1:${server.address().port}/v1`;
    providers[api] = { url, api, key_env: `KEY_${api.toUpperCase()}`, ...keys[api] };
    l.env[`KEY_${api.toUpperCase()}`] = `secret-${api}`;
  }
  mkdirSync(l.env.AGENT_CONFIG, { recursive: true });
  writeFileSync(join(l.env.AGENT_CONFIG, "config.json"), JSON.stringify({ providers, ...config }));
  const agent = (...a) => execFileSync(BIN, a, { env: l.env, encoding: "utf8" }).trim();
  const token = agent("gateway", "token");
  const serve = async (more) => {
    const child = spawn(BIN, ["gateway", "serve", "--bind", "127.0.0.1:0", ...more], {
      env: l.env,
    });
    t.after(() => child.kill());
    let err = "";
    child.stderr.on("data", (x) => (err += x));
    const [first] = await Promise.race([
      once(child.stdout, "data"),
      once(child, "close").then(() => [Buffer.from("")]),
    ]);
    return { url: /http:\S+/u.exec(String(first))?.[0], err: () => err, child };
  };
  const up = await serve(words);
  const ask = async (path, body, more = {}) => {
    const r = await fetch(up.url + path, {
      method: body === undefined ? "GET" : "POST",
      headers: { authorization: `Bearer ${more.token ?? token}`, ...more.headers },
      body: body === undefined || typeof body === "string" ? body : JSON.stringify(body),
    });
    const text = await r.text();
    let json;
    try {
      json = JSON.parse(text);
    } catch {}
    return { status: r.status, headers: r.headers, text, json };
  };
  return { ...l, asked, up, ask, token, agent, serve };
}

const events = (text) => [...text.matchAll(/^data: (\{.*\})$/gmu)].map(([, x]) => JSON.parse(x));

const schema = { type: "object", properties: { path: { type: "string" } } };
/** The same talk in the three forms: a question, a call, its answer. */
const forms = {
  "/v1/chat/completions": {
    body: {
      messages: [
        { role: "system", content: "Be brief." },
        { role: "user", content: "read a.txt" },
        {
          role: "assistant",
          content: null,
          tool_calls: [
            {
              id: "k1",
              type: "function",
              function: { name: "read", arguments: '{"path":"a.txt"}' },
            },
          ],
        },
        { role: "tool", tool_call_id: "k1", content: "hello" },
      ],
      tools: [
        { type: "function", function: { name: "read", description: "r", parameters: schema } },
      ],
      max_tokens: 900,
    },
    said(r, live) {
      if (!live) {
        const { message, finish_reason } = r.json.choices[0];
        const [c] = message.tool_calls;
        return [message.content, c.function.name, JSON.parse(c.function.arguments), finish_reason];
      }
      const d = events(r.text).flatMap((e) => e.choices);
      const c = d.flatMap((x) => x.delta.tool_calls ?? [])[0];
      assert.match(r.text, /data: \[DONE\]\n\n$/u);
      return [
        d.map((x) => x.delta.content ?? "").join(""),
        c.function.name,
        JSON.parse(c.function.arguments),
        d.at(-1).finish_reason,
      ];
    },
    end: "tool_calls",
  },
  "/v1/messages": {
    body: {
      system: [{ type: "text", text: "Be brief." }],
      messages: [
        { role: "user", content: "read a.txt" },
        {
          role: "assistant",
          content: [{ type: "tool_use", id: "k1", name: "read", input: { path: "a.txt" } }],
        },
        {
          role: "user",
          content: [
            { type: "tool_result", tool_use_id: "k1", content: [{ type: "text", text: "hello" }] },
          ],
        },
      ],
      tools: [{ name: "read", description: "r", input_schema: schema }],
      max_tokens: 900,
    },
    said(r, live) {
      if (!live) {
        const by = Object.fromEntries(r.json.content.map((c) => [c.type, c]));
        return [by.text.text, by.tool_use.name, by.tool_use.input, r.json.stop_reason];
      }
      const all = events(r.text);
      const blocks = [];
      for (const e of all) {
        if (e.type === "content_block_start") {
          assert.equal(e.index, blocks.length);
          blocks.push({ ...e.content_block, json: "" });
        }
        if (e.type === "content_block_delta") {
          blocks[e.index].text += e.delta.text ?? "";
          blocks[e.index].json += e.delta.partial_json ?? "";
        }
      }
      assert.equal(all.at(-1).type, "message_stop");
      const by = Object.fromEntries(blocks.map((c) => [c.type, c]));
      const { stop_reason } = all.find((e) => e.type === "message_delta").delta;
      return [by.text.text, by.tool_use.name, JSON.parse(by.tool_use.json), stop_reason];
    },
    end: "tool_use",
  },
  "/v1/responses": {
    body: {
      instructions: "Be brief.",
      input: [
        { role: "user", content: [{ type: "input_text", text: "read a.txt" }] },
        { type: "function_call", call_id: "k1", name: "read", arguments: '{"path":"a.txt"}' },
        { type: "function_call_output", call_id: "k1", output: "hello" },
      ],
      tools: [{ type: "function", name: "read", description: "r", parameters: schema }],
      max_output_tokens: 900,
      store: false,
    },
    said(r, live) {
      const done = live ? events(r.text).at(-1).response : r.json;
      if (live) {
        const said = events(r.text).filter((e) => e.type === "response.output_text.delta");
        assert.equal(
          said.map((e) => e.delta).join(""),
          done.output.find((o) => o.type === "message").content[0].text,
        );
        const items = events(r.text).filter((e) => e.type === "response.output_item.done");
        assert.deepEqual(
          items.map((e) => e.item.type),
          done.output.map((o) => o.type),
        );
      }
      const c = done.output.find((o) => o.type === "function_call");
      const m = done.output.find((o) => o.type === "message");
      return [m.content[0].text, c.name, JSON.parse(c.arguments), done.status];
    },
    end: "completed",
  },
};

for (const [path, form] of Object.entries(forms))
  for (const api of ["anthropic", "responses", "gemini", "chat"])
    test(`${path} before a server that speaks ${api}`, async (t) => {
      const step = { say: "I look.", calls: [["read", { path: "b.txt" }]] };
      const g = await gate(t, [step, step]);
      for (const stream of [false, true]) {
        const r = await g.ask(path, { model: `${api}/m1`, stream, ...form.body });
        assert.equal(r.status, 200, r.text);
        const native = { "/v1/chat/completions": "chat", "/v1/messages": "anthropic" }[path];
        // The stand-in's own end is not what matters where nothing is translated.
        const got = form.said(r, stream);
        assert.deepEqual(got.slice(0, 3), ["I look.", "read", { path: "b.txt" }]);
        if (native !== api) assert.equal(got[3], form.end);
      }
      for (const q of g.asked) {
        assert.equal(q.api, api);
        assert.ok(JSON.stringify(q.headers).includes(`secret-${api}`));
        assert.ok(!JSON.stringify(q.headers).includes(g.token));
        const sent = JSON.stringify(q.body);
        for (const x of ["Be brief.", "read a.txt", "hello", "a.txt", "900"])
          assert.ok(sent.includes(x), `${x} is not in ${sent}`);
      }
      const { usage } = (await g.ask("/v1/usage")).json;
      assert.deepEqual([usage[0].model, usage[0].requests, usage[0].in], [`${api}/m1`, 2, 200]);
    });

test("what goes through as it is keeps every field, and the answer every byte", async (t) => {
  const g = await gate(t, [{ think: "hm", say: "Yes." }]);
  const body = {
    model: "anthropic/m1",
    messages: [
      {
        role: "user",
        content: [{ type: "text", text: "hi", cache_control: { type: "ephemeral" } }],
      },
    ],
    max_tokens: 5,
    metadata: { user_id: "u" },
    stream: true,
  };
  const headers = { "anthropic-version": "2023-06-01", "anthropic-beta": "one-2026,two" };
  const r = await g.ask("/v1/messages", body, { headers });
  assert.equal(r.text, speak.anthropic({ think: "hm", say: "Yes." }, 1, true));
  assert.deepEqual(g.asked[0].body, { ...body, model: "m1" });
  assert.equal(g.asked[0].headers["anthropic-version"], "2023-06-01");
  assert.equal(g.asked[0].headers["anthropic-beta"], "one-2026,two");
});

test("nobody gets in without a token, and nobody hears a key", async (t) => {
  const g = await gate(t, []);
  assert.equal(statSync(join(g.env.AGENT_CONFIG, "gateway.token")).mode & 0o777, 0o600);
  for (const path of ["/v1/models", "/v1/usage", "/v1/messages"])
    assert.equal((await g.ask(path, undefined, { token: "wrong" })).status, 401);
  assert.equal((await g.ask("/healthz", undefined, { token: "wrong" })).status, 200);
  const models = await g.ask("/v1/models");
  assert.deepEqual(models.json.data.map((m) => m.id).sort(), [
    "anthropic/m1",
    "chat/m1",
    "gemini/m1",
    "responses/m1",
  ]);
  const check = await g.ask("/v1/credentials/check");
  assert.equal(ours(check.json.credentials).filter((c) => c.ok).length, 4);
  assert.ok(!(models.text + check.text).includes("secret-"));
  const none = await g.ask("/v1/chat/completions", { model: "nobody/x", messages: [] });
  assert.equal(none.status, 404);
  assert.match(none.json.error.message, /Unknown model/);
  const old = g.agent("gateway", "token");
  assert.equal(old, g.token);
  assert.notEqual(g.agent("gateway", "token", "--regenerate"), old);
});

test("a client token reaches only its models and accounts", async (t) => {
  const sum = createHash("sha256").update("ci-token").digest("hex");
  const g = await gate(t, [{ say: "For CI." }]);
  const file = join(g.root, "clients.json");
  const put = (x) => writeFileSync(file, JSON.stringify(x));
  put({ ci: { tokenSha256: sum, models: ["chat/m1", "anthropic/*"] } });
  const up = await g.serve(["--clients", file]);
  g.up.url = up.url;
  const talk = { messages: [{ role: "user", content: "hi" }], metadata: { a: 1 } };
  const ci = { token: "ci-token" };
  const yes = await g.ask("/v1/chat/completions", { model: "chat/m1", ...talk }, ci);
  assert.equal(yes.json.choices[0].message.content, "For CI.");
  assert.equal(g.asked[0].body.metadata, undefined);
  assert.equal(
    (await g.ask("/v1/chat/completions", { model: "gemini/m1", ...talk }, ci)).status,
    404,
  );
  assert.equal((await g.ask("/v1/usage", undefined, ci)).status, 403);
  assert.deepEqual(
    (await g.ask("/v1/models", undefined, ci)).json.data.map((m) => m.id),
    ["anthropic/m1", "chat/m1"],
  );
  assert.equal((await g.ask("/v1/usage")).json.usage[0].client, "ci");
  put({ ci: { tokenSha256: sum, accounts: { chat: ["team"] } } });
  const poor = await g.ask("/v1/chat/completions", { model: "chat/m1", ...talk }, ci);
  assert.equal(poor.status, 401);
  assert.equal(
    (await g.ask("/v1/chat/completions", { model: "gemini/m1", ...talk }, ci)).status,
    404,
  );
  assert.equal(g.asked.length, 1);
  put({});
  assert.equal((await g.ask("/v1/models", undefined, ci)).status, 401);
  put({ ci: { tokenSha256: sum, model: [] } });
  assert.equal((await g.ask("/v1/models", undefined, ci)).status, 401);
  assert.equal((await g.ask("/v1/models")).status, 200);
  const bad = await g.serve(["--clients", file]);
  assert.equal(bad.url, undefined);
  assert.match(bad.err(), /unknown field model/);
  for (const [client, why] of [
    [{ models: ["chat/m1"], accounts: { gemini: ["a"] } }, /`accounts` names no chat/],
    [{ accounts: { "my chat": ["a"] } }, /is no provider's name/],
    [{ models: ["m1"] }, /a grant is provider\/model/],
  ]) {
    put({ ci: { tokenSha256: sum, ...client } });
    const no = await g.serve(["--clients", file]);
    assert.equal(no.url, undefined);
    assert.match(no.err(), why);
  }
});

test("the next model, or key, takes over when one is used up", async (t) => {
  const busy = {
    status: 429,
    body: '{"error":{"message":"slow down"}}',
    heads: { "retry-after": "7" },
  };
  const g = await gate(t, [busy, { say: "Second." }, busy, busy], {
    config: {
      models: { best: { model: "anthropic/m1", request: { top_k: 5 } }, spare: "chat/m1" },
    },
  });
  const body = { messages: [{ role: "user", content: "hi" }], max_tokens: 9 };
  const r = await g.ask("/v1/messages", { model: "@best,@spare", ...body });
  assert.equal(r.json.content[0].text, "Second.", r.text);
  assert.deepEqual(
    g.asked.map((q) => q.api),
    ["anthropic", "chat"],
  );
  assert.equal(g.asked[0].body.top_k, 5);
  const no = await g.ask("/v1/messages", { model: "best,spare", ...body });
  assert.equal(no.status, 429);
  assert.equal(no.json.type, "error");
  assert.match(no.json.error.message, /slow down/);
});

test("speech, vectors, forms and films go to the server of their model", async (t) => {
  const film = {
    id: "job 7/x".replace(/[ /]/gu, "-"),
    status: "queued",
    polling_url: "https://far/x",
  };
  const g = await gate(t, [
    { raw: '{"data":[1]}', kind: "application/json" },
    { raw: Buffer.from([0, 255, 10, 13]), kind: "audio/mpeg" },
    { raw: '{"text":"hi"}', kind: "application/json" },
    { raw: JSON.stringify(film), kind: "application/json" },
    { raw: JSON.stringify({ ...film, status: "done" }), kind: "application/json" },
    { raw: "film", kind: "video/mp4" },
  ]);
  const vec = await g.ask("/v1/embeddings", { model: "chat/e1", input: "x" });
  assert.equal(vec.text, '{"data":[1]}');
  assert.deepEqual(JSON.parse(g.asked[0].raw), { model: "e1", input: "x" });
  const head = { authorization: `Bearer ${g.token}` };
  const speech = await fetch(`${g.up.url}/v1/audio/speech`, {
    method: "POST",
    headers: head,
    body: JSON.stringify({ model: "chat/tts", input: "x" }),
  });
  assert.deepEqual([...new Uint8Array(await speech.arrayBuffer())], [0, 255, 10, 13]);
  assert.equal(speech.headers.get("content-type"), "audio/mpeg");
  const form = new FormData();
  form.set("file", new Blob([new Uint8Array([1, 0, 200])]), "a.wav");
  form.set("model", "chat/whisper");
  const heard = await fetch(`${g.up.url}/v1/audio/transcriptions`, {
    method: "POST",
    headers: head,
    body: form,
  });
  assert.deepEqual(await heard.json(), { text: "hi" });
  const sent = await new Response(g.asked[2].raw, {
    headers: { "content-type": g.asked[2].headers["content-type"] },
  }).formData();
  assert.equal(sent.get("model"), "whisper");
  assert.deepEqual([...new Uint8Array(await sent.get("file").arrayBuffer())], [1, 0, 200]);
  const job = (await g.ask("/v1/videos", { model: "chat/film", prompt: "x" })).json;
  assert.equal(job.polling_url, `/v1/videos/${job.id}`);
  assert.equal((await g.ask(`/v1/videos/${job.id}`)).json.status, "done");
  assert.equal(g.asked[4].url, `/v1/videos/${film.id}`);
  assert.equal((await g.ask(`/v1/videos/${job.id}/content`)).text, "film");
  assert.equal((await g.ask("/v1/videos/film_zz")).status, 404);
  assert.equal((await g.ask("/v1/embeddings", { model: "anthropic/m1" })).status, 400);
});

test("without tokens only programs here may ask, and no web page", async (t) => {
  const g = await gate(t, [], { words: ["--no-auth"] });
  assert.equal((await g.ask("/v1/models", undefined, { token: "none" })).status, 200);
  const from = (headers) =>
    new Promise((r) => {
      request(`${g.up.url}/v1/models`, { headers }, (x) => r(x.resume().statusCode)).end();
    });
  assert.equal(await from({ origin: "https://evil.example" }), 403);
  assert.equal(await from({ host: "evil.example" }), 403);
  const open = await g.serve(["--no-auth", "--bind", "0.0.0.0:0"]);
  assert.equal(open.url, undefined);
});

test("stdio: many requests at once, answered as each is done", async (t) => {
  const g = await gate(t, []);
  const child = spawn(BIN, ["gateway", "stdio"], { env: g.env });
  let out = "";
  child.stdout.on("data", (x) => (out += x));
  const messages = [{ role: "user", content: "hi" }];
  const lines = [];
  for (let id = 0; id < 12; id++)
    lines.push({
      id,
      path: "/v1/chat/completions",
      body: { model: "chat/m1", stream: id % 2 > 0, messages },
    });
  lines.push({ id: "m", path: "/v1/models" });
  child.stdin.end(`${lines.map((l) => JSON.stringify(l)).join("\n")}\nnonsense`);
  const [code] = await once(child, "close");
  assert.equal(code, 0);
  const [ready, ...rest] = out
    .trim()
    .split("\n")
    .map((l) => JSON.parse(l));
  assert.equal(ready.ready, true);
  assert.equal(rest.length, 14);
  for (const l of lines) {
    const a = rest.find((r) => r.id === l.id);
    assert.equal(a.status, 200, JSON.stringify(a));
    if (l.body) assert.equal(typeof a.body, l.body.stream ? "string" : "object");
  }
  assert.equal(rest.find((r) => r.id === null).status, 400);
});

test("who sends half a request holds up nobody", async (t) => {
  const g = await gate(t, []);
  const slow = connect(Number(new URL(g.up.url).port), "127.0.0.1");
  slow.write("GET /healthz HTTP/1.1\r\nHost: x");
  await new Promise((r) => setTimeout(r, 100));
  assert.equal((await g.ask("/healthz")).status, 200);
  slow.write("\r\n\r\n");
  const [first] = await once(slow, "data");
  assert.match(String(first), /^HTTP\/1\.1 200/);
});

test("status and check", async (t) => {
  const g = await gate(t, []);
  const at = g.up.url.slice(7);
  const status = JSON.parse(g.agent("gateway", "status", "--json", "--bind", at));
  assert.equal(status.running, true);
  assert.deepEqual([status.broker, status.brokerConfigured], [null, false]);
  assert.equal(status.tokenPresent, true);
  // The servers live in this process, so it must not stand still meanwhile.
  const run = promisify(execFile);
  const { stdout } = await run(BIN, ["gateway", "check", "--json"], { env: g.env });
  assert.deepEqual(
    ours(JSON.parse(stdout)).map((c) => c.ok),
    [true, true, true, true],
  );
  assert.ok(!stdout.includes("secret-"));
});

test("a role takes its model and then its chain, and any refusal moves on", async (t) => {
  const no = { status: 404, body: '{"error":{"message":"not that"}}' };
  const g = await gate(t, [no, { say: "Third." }, no], {
    config: {
      modelRoles: { smol: "anthropic/m1" },
      retry: { fallback_chains: { smol: ["responses/m1"], "chat/m1": [] } },
    },
  });
  const body = { messages: [{ role: "user", content: "hi" }], max_tokens: 9 };
  const r = await g.ask("/v1/messages", { model: "@smol", ...body });
  assert.equal(r.json.content[0].text, "Third.", r.text);
  assert.deepEqual(
    g.asked.map((q) => q.api),
    ["anthropic", "responses"],
  );
  const alone = await g.ask("/v1/messages", { model: "chat/m1", ...body });
  assert.equal(alone.status, 404);
  assert.equal(g.asked.length, 3);
  const rows = (await g.ask("/v1/models")).json.data;
  const row = rows.find((m) => m.id === "anthropic/m1");
  assert.deepEqual(
    [row.api, row.display_name, row.input_modalities],
    ["anthropic-messages", "m1", ["text", "image"]],
  );
});

test("systemone goes to the server of its model, under both names", async (t) => {
  const answer = { raw: '{"verdict":"yes"}', kind: "application/json" };
  const g = await gate(t, [answer, answer]);
  for (const path of ["/v1/systemone", "/alpha/decisions"]) {
    const r = await g.ask(path, { model: "chat/judge", state: "s" });
    assert.equal(r.json?.verdict, "yes", r.text);
    assert.equal(g.asked.at(-1).url, "/v1/systemone");
    assert.equal(g.asked.at(-1).body.model, "judge");
  }
});

test("an answer that is not streamed says what it cost, where the price is known", async (t) => {
  const g = await gate(t, [{ say: "Priced." }], { keys: { chat: { price: [1, 2, 0.5] } } });
  const talk = { model: "chat/m1", messages: [{ role: "user", content: "hi" }] };
  const r = await g.ask("/v1/chat/completions", talk);
  // 40 tokens read and 60 from the cache, 7 written, per million.
  assert.equal(r.headers.get("x-litellm-response-cost"), "0.000084");
});

test("omp's attribution headers name who used the gateway, and are not passed on", async (t) => {
  const g = await gate(t, [{ say: "one" }, { say: "two" }]);
  const talk = { model: "chat/m1", messages: [{ role: "user", content: "hi" }] };
  await g.ask("/v1/chat/completions", talk, {
    headers: { "x-omp-hostname": "box", "x-omp-app": "ci-bot", "x-omp-install-id": "i-1" },
  });
  await g.ask("/v1/chat/completions", talk, { headers: { "x-omp-install-id": "i-2" } });
  const who = (await g.ask("/v1/usage")).json.usage.map((u) => u.client).sort();
  assert.deepEqual(who, ["box/ci-bot", "i-2"]);
  assert.ok(g.asked.every((a) => !Object.keys(a.headers).some((h) => h.startsWith("x-omp"))));
});

test("a client token's own tier, user and retention are dropped on the way through", async (t) => {
  const sum = createHash("sha256").update("ci-token").digest("hex");
  const g = await gate(t, [{ say: "one" }, { say: "two" }]);
  const file = join(g.root, "clients.json");
  writeFileSync(file, JSON.stringify({ ci: { tokenSha256: sum } }));
  const up = await g.serve(["--clients", file]);
  const talk = {
    model: "chat/m1",
    messages: [{ role: "user", content: "hi" }],
    temperature: 0,
    metadata: { a: 1 },
    service_tier: "priority",
    user: "someone",
    safety_identifier: "s",
    prompt_cache_retention: "24h",
  };
  const gone = ["metadata", "service_tier", "user", "safety_identifier", "prompt_cache_retention"];
  const ask = (token) =>
    fetch(`${up.url}/v1/chat/completions`, {
      method: "POST",
      headers: { authorization: `Bearer ${token}` },
      body: JSON.stringify(talk),
    });
  assert.equal((await ask("ci-token")).status, 200);
  assert.deepEqual(
    gone.filter((k) => k in g.asked[0].body),
    [],
  );
  assert.equal(g.asked[0].body.temperature, 0);
  assert.equal((await ask(g.token)).status, 200);
  assert.deepEqual(
    gone.filter((k) => k in g.asked[1].body),
    gone,
  );
});

test("the model list is kept for a quarter of an hour, then asked again", async (t) => {
  const g = await gate(t, []);
  const ids = async () => (await g.ask("/v1/models")).json.data.map((m) => m.id);
  assert.ok((await ids()).includes("chat/m1"));
  const file = join(g.env.AGENT_STATE, "gateway-models.json");
  const kept = JSON.parse(readFileSync(file, "utf8"));
  writeFileSync(file, JSON.stringify({ ...kept, models: ["chat/kept"] }));
  assert.deepEqual(await ids(), ["chat/kept"]);
  writeFileSync(file, JSON.stringify({ ...kept, at: kept.at - 901, models: ["chat/kept"] }));
  assert.ok((await ids()).includes("chat/m1"));
});

test("/v1/models says what each model is for, and chat routes refuse the rest", async (t) => {
  const config = { models: { "text-embedding-9": "chat/text-embedding-9" } };
  const g = await gate(t, [], { config });
  for (const [model, kind, route] of [
    ["chat/text-embedding-9", "an embedding", "embeddings"],
    ["chat/whisper-1", "a stt", "audio/transcriptions"],
    ["chat/tts-1", "a tts", "audio/speech"],
  ]) {
    const body = { model, messages: [{ role: "user", content: "hi" }] };
    const no = await g.ask("/v1/chat/completions", body);
    assert.equal(no.status, 400, no.text);
    assert.equal(no.json.error.message, `Model ${model} is ${kind} model; use POST /v1/${route}`);
  }
  assert.equal(g.asked.length, 0);
  const rows = (await g.ask("/v1/models")).json.data;
  assert.equal(rows.find((r) => r.id === "text-embedding-9").kind, "embedding");
  assert.equal(rows.find((r) => r.id === "chat/m1").kind, undefined);
});

test("images and rerank go through, preflights are answered and uploads are capped", async (t) => {
  const g = await gate(t, [
    { raw: '{"data":[]}', kind: "application/json" },
    { raw: '{"results":[]}', kind: "application/json" },
  ]);
  assert.equal((await g.ask("/v1/images", { model: "chat/i1", prompt: "x" })).status, 200);
  assert.equal(g.asked[0].url, "/v1/images/generations");
  assert.equal((await g.ask("/v1/rerank", { model: "chat/r1", query: "x" })).status, 200);
  assert.equal(g.asked[1].url, "/v1/rerank");
  const pre = await fetch(`${g.up.url}/v1/chat/completions`, { method: "OPTIONS" });
  assert.equal(pre.status, 204);
  assert.match(pre.headers.get("access-control-allow-headers"), /Authorization/);
  const big = { model: "chat/e1", input: "x".repeat(8 * 1_048_576) };
  assert.equal((await g.ask("/v1/embeddings", big)).status, 413);
  assert.equal(g.asked.length, 2);
});

test("Spotlight is forwarded as it is, under the gateway's stencil key", async (t) => {
  const got = [];
  const cloud = createServer(async (req, res) => {
    got.push({ method: req.method, url: req.url, headers: req.headers });
    got.at(-1).raw = Buffer.concat(await req.toArray());
    if (req.method === "GET") return res.writeHead(204).end();
    res.writeHead(429, { "retry-after": "3", "stencil-cost-usd": "0.01" }).end('{"code":"busy"}');
  }).listen(0, "127.0.0.1");
  await once(cloud, "listening");
  t.after(() => cloud.close());
  const g = await gate(t, []);
  const serve = async (env) => {
    const child = spawn(BIN, ["gateway", "serve", "--bind", "127.0.0.1:0"], { env });
    t.after(() => child.kill());
    const [first] = await once(child.stdout, "data");
    return /http:\S+/u.exec(String(first))[0];
  };
  const env = { ...g.env, STENCIL_CLOUD_URL: `http://127.0.0.1:${cloud.address().port}` };
  const auth = { authorization: `Bearer ${g.token}` };
  const none = await fetch(`${await serve(env)}/v1/spotlight`, { headers: auth });
  assert.equal(none.status, 401);
  const url = `${await serve({ ...env, STENCIL_API_KEY: "st-1" })}/v1/spotlight`;
  assert.equal((await fetch(url, { headers: auth })).status, 204);
  const packed = gzipSync('{"model":"s1"}');
  const headers = { ...auth, "content-encoding": "gzip" };
  const r = await fetch(url, { method: "POST", headers, body: packed });
  assert.equal(r.status, 429);
  assert.equal(r.headers.get("retry-after"), "3");
  assert.equal(r.headers.get("stencil-cost-usd"), "0.01");
  assert.equal(await r.text(), '{"code":"busy"}');
  const sent = got.at(-1);
  assert.equal(sent.url, "/v1/spotlight");
  assert.equal(sent.headers.authorization, "Bearer st-1");
  assert.equal(sent.headers["content-encoding"], "gzip");
  assert.deepEqual(sent.raw, packed);
  const post = (body, more) => fetch(url, { method: "POST", headers: { ...auth, ...more }, body });
  assert.equal((await post("{}", { "content-encoding": "br" })).status, 415);
  assert.equal((await post("{not")).status, 400);
  assert.equal(got.length, 2);
});

test("status judges the token and the broker, not the listener", async (t) => {
  const g = await gate(t, []);
  const run = promisify(execFile);
  const status = async (more = {}) =>
    JSON.parse(
      (
        await run(BIN, ["gateway", "status", "--json", "--bind", "127.0.0.1:1"], {
          env: { ...g.env, ...more },
        })
      ).stdout,
    );
  const quiet = await status();
  assert.deepEqual([quiet.token, quiet.broker, quiet.running], [true, null, false]);
  await assert.rejects(
    status({ AGENT_BROKER_URL: "http://127.0.0.1:1", AGENT_BROKER_TOKEN: "x" }),
    (e) => JSON.parse(e.stdout).broker === false,
  );
});
