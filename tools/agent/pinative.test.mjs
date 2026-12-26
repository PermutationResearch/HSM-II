// The pi-native transport and the delta tunnel: our gateway on one side, our
// chat on the other, and a stand-in model server behind.
import { createServer } from "node:http";
import assert from "node:assert/strict";
import { execFile, execFileSync, spawn } from "node:child_process";
import { promisify } from "node:util";
import { mkdirSync, writeFileSync } from "node:fs";
import { once } from "node:events";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, lab } from "./chat-bench.mjs";

// Not the blocking kind: the stand-in model server lives in this process.
const run = promisify(execFile);
const events = (text) => [...text.matchAll(/^data: (\{.*\})$/gmu)].map(([, x]) => JSON.parse(x));

/** A gateway before the lab's model server, and a chat that borrows from it. */
async function far(t, steps, { own = {}, more = {} } = {}) {
  const l = await lab(t, steps);
  const up = l.url;
  const gw = {
    ...l.env,
    AGENT_CONFIG: join(l.root, "gw"),
    AGENT_STATE: join(l.root, "gw-state"),
    UPKEY: "k-up",
  };
  mkdirSync(gw.AGENT_CONFIG, { recursive: true });
  writeFileSync(
    join(gw.AGENT_CONFIG, "config.json"),
    JSON.stringify({ providers: { up: { url: up, key_env: "UPKEY" } }, ...own }),
  );
  const token = execFileSync(BIN, ["gateway", "token"], { env: gw, encoding: "utf8" }).trim();
  const child = spawn(BIN, ["gateway", "serve", "--bind", "127.0.0.1:0"], { env: gw });
  t.after(() => child.kill());
  let log = "";
  child.stderr.on("data", (x) => (log += x));
  const [first] = await once(child.stdout, "data");
  const url = /http:\S+/u.exec(String(first))[0];
  mkdirSync(l.env.AGENT_CONFIG, { recursive: true });
  writeFileSync(
    join(l.env.AGENT_CONFIG, "config.json"),
    JSON.stringify({
      providers: {
        far: { url: `${url}/v1`, transport: "pi-native", key_env: "FARKEY" },
        ...more,
      },
    }),
  );
  l.env.FARKEY = token;
  const ask = async (path, body, headers = {}) => {
    const r = await fetch(url + path, {
      method: body === undefined ? "GET" : "POST",
      headers: { authorization: `Bearer ${token}`, ...headers },
      body: body === undefined ? body : JSON.stringify(body),
    });
    const text = await r.text();
    let json;
    try {
      json = JSON.parse(text);
    } catch {}
    return { status: r.status, text, json };
  };
  return { ...l, url, token, ask, log: () => log };
}

const context = {
  systemPrompt: ["Be brief."],
  messages: [
    { role: "user", content: "read a.txt" },
    {
      role: "assistant",
      content: [
        { type: "thinking", thinking: "hm" },
        { type: "toolCall", id: "k1", name: "read", arguments: { path: "a.txt" } },
      ],
    },
    {
      role: "toolResult",
      toolCallId: "k1",
      toolName: "read",
      content: [{ type: "text", text: "hello" }],
    },
  ],
  tools: [{ name: "read", description: "r", parameters: { type: "object", properties: {} } }],
};

test("/v1/pi/stream answers in pi's own events, or in one message", async (t) => {
  const call = [["read", { path: "b.txt" }]];
  const g = await far(t, [{ say: "Looking.", calls: call }, { say: "Done." }]);
  const options = { maxTokens: 99, temperature: 0.5, unknown: 1, reasoning: null };
  const r = await g.ask("/v1/pi/stream", { modelId: "up/m", context, options });
  assert.equal(r.status, 200, r.text);
  const all = events(r.text);
  assert.equal(all[0].type, "start");
  assert.match(r.text, /data: \[DONE\]\n\n$/u);
  const said = all.filter((e) => e.type === "text_delta").map((e) => e.delta);
  assert.equal(said.join(""), "Looking.");
  const end = all.find((e) => e.type === "toolcall_end").toolCall;
  assert.deepEqual([end.name, end.arguments], ["read", { path: "b.txt" }]);
  const done = all.at(-1);
  assert.equal(done.type, "done");
  assert.equal(done.reason, "toolUse");
  assert.deepEqual(
    done.message.content.map((c) => c.type),
    ["text", "toolCall"],
  );
  assert.deepEqual(
    [done.message.usage.input, done.message.usage.cacheRead, done.message.usage.output],
    [40, 60, 7],
  );
  const up = g.asked[0].body;
  assert.equal(up.max_tokens, 99);
  assert.equal(up.temperature, 0.5);
  assert.deepEqual(
    up.messages.map((m) => m.role),
    ["system", "user", "assistant", "tool"],
  );
  assert.equal(up.messages[2].tool_calls[0].function.arguments, '{"path":"a.txt"}');
  assert.equal(up.tools[0].function.name, "read");
  const one = await g.ask("/v1/pi/stream", { model: { id: "up/m" }, context, stream: false });
  assert.equal(one.json.message.content[0].text, "Done.");
  assert.equal(one.json.message.stopReason, "stop");
});

test("/v1/pi/stream refuses what is no request, and names the error", async (t) => {
  const g = await far(t, [{ status: 429, body: '{"error":{"message":"slow down"}}' }]);
  for (const body of [
    { context },
    { modelId: "up/m" },
    { modelId: "up/m", context: { messages: "x" } },
    { modelId: "up/m", context: { messages: context.messages, tools: {} } },
  ]) {
    const r = await g.ask("/v1/pi/stream", body);
    assert.ok([400, 404].includes(r.status), `${r.status} ${r.text}`);
  }
  const r = await g.ask("/v1/pi/stream", { modelId: "up/m", context });
  assert.equal(r.status, 429);
  assert.equal(r.json.error.type, "rate_limit_error");
});

test("/v1/pi/models lists the models as specs, and a chat picks from them", async (t) => {
  const g = await far(t, []);
  const r = await g.ask("/v1/pi/models");
  assert.equal(r.status, 200, r.text);
  const m = r.json.models.find((x) => x.provider === "up" && x.id === "m");
  assert.ok(m, r.text);
  const { stdout: listed } = await run(BIN, ["models", "far"], { env: g.env });
  assert.match(listed, /^far\/up\/m$/mu);
});

test("/v1/pi/models offers the thinking levels for a maker's API and for no other", async (t) => {
  const g = await far(t, [], {
    own: {
      providers: {
        up: { url: "http://127.0.0.1:9/v1", key_env: "UPKEY" },
        maker: { url: "http://127.0.0.1:9/v1", key_env: "UPKEY", api: "anthropic" },
      },
      models: {
        thinker: "maker/claude-sonnet-5-5",
        older: "maker/claude-3-5-haiku",
        set: { model: "maker/mine", think: "high" },
        plain: "up/claude-sonnet-5-5",
      },
    },
  });
  const { models } = (await g.ask("/v1/pi/models")).json;
  const of = (provider, id) => models.find((x) => x.provider === provider && x.id === id);
  const known = of("maker", "claude-sonnet-5-5");
  assert.deepEqual(known?.thinking, {
    efforts: ["minimal", "low", "medium", "high", "xhigh", "max"],
    mode: "effort",
  });
  assert.equal(known.reasoning, true);
  assert.equal(of("maker", "mine")?.reasoning, true);
  // A model not known to think, and one behind another's API, are offered none.
  assert.equal(of("maker", "claude-3-5-haiku")?.thinking, undefined);
  assert.equal(of("up", "claude-sonnet-5-5")?.thinking, undefined);
});

test("/v1/pi/models takes each model's levels from its provider's own list", async (t) => {
  const yes = { supported: true };
  const no = { supported: false };
  const lists = {
    maker: [
      {
        id: "claude-new",
        capabilities: {
          effort: { supported: true, low: yes, medium: no, high: yes, max: no },
          thinking: yes,
        },
      },
      { id: "claude-opus-5-5", capabilities: { effort: no, thinking: no } },
    ],
    router: [
      { id: "a", reasoning: { supported_efforts: ["high", "low", "none"] } },
      { id: "b", supported_reasoning_levels: [{ effort: "medium" }] },
      { id: "gpt-5", reasoning: false },
      { id: "c" },
    ],
  };
  const server = createServer((req, res) => {
    const data = lists[req.url.split("/")[1]];
    res.end(JSON.stringify({ data }));
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => server.close());
  const url = `http://127.0.0.1:${server.address().port}`;
  const g = await far(t, [], {
    own: {
      providers: {
        maker: { url: `${url}/maker`, key_env: "UPKEY", api: "anthropic" },
        router: { url: `${url}/router`, key_env: "UPKEY" },
      },
    },
  });
  const { models } = (await g.ask("/v1/pi/models")).json;
  const efforts = (provider, id) => {
    const m = models.find((x) => x.provider === provider && x.id === id);
    assert.ok(m, `${provider}/${id}`);
    return m.thinking?.efforts;
  };
  assert.deepEqual(efforts("maker", "claude-new"), ["low", "high"]);
  assert.equal(efforts("maker", "claude-opus-5-5"), undefined);
  assert.deepEqual(efforts("router", "a"), ["low", "high"]);
  assert.deepEqual(efforts("router", "b"), ["medium"]);
  assert.equal(efforts("router", "gpt-5"), undefined);
  assert.equal(efforts("router", "c"), undefined);
});

test("a chat over pi-native sends its requests through the delta tunnel", async (t) => {
  const g = await far(t, [
    { say: "I look.", calls: [["read", { path: "greet.txt" }]] },
    { say: "It says hello." },
  ]);
  const r = await g.pipe("", "--fleeting", "--model", "far/up/m", "--say", "what is in greet.txt?");
  assert.equal(r.code, 0, r.err);
  assert.match(r.out, /It says hello\./u);
  assert.match(JSON.stringify(g.asked[1].body.messages), /hello/u);
  const sizes = [...g.log().matchAll(/tunnel \/v1\/pi\/stream: (\d+) of (\d+) bytes were new/gu)];
  assert.equal(sizes.length, 2, g.log());
  const [, second] = sizes;
  assert.ok(Number(second[1]) < Number(second[2]) / 2, `${second[1]} of ${second[2]}`);
});

test("providers.delta_tunnel false keeps a pi-native chat on plain requests", async (t) => {
  const g = await far(t, [{ say: "Plain." }], { more: { delta_tunnel: false } });
  const r = await g.pipe("", "--fleeting", "--model", "far/up/m", "--say", "hi");
  assert.equal(r.code, 0, r.err);
  assert.match(r.out, /Plain\./u);
  assert.match(g.log(), /POST \/v1\/pi\/stream 200/u);
  assert.doesNotMatch(g.log(), /tunnel/u);
});

test("the tunnel wants the token, and carries only the routes for models", async (t) => {
  const g = await far(t, []);
  const no = await fetch(`${g.url}/v1/tunnel`);
  assert.equal(no.status, 401);
  const plain = await g.ask("/v1/tunnel");
  assert.equal(plain.status, 426);
});

test("gateway check --strict also asks each key for a completion", async (t) => {
  const used = { status: 429, body: '{"error":{"message":"used up"}}' };
  const g = await far(t, [{ say: "ok" }, used, used, used]);
  const env = { ...g.env, AGENT_CONFIG: join(g.root, "gw"), UPKEY: "k-up" };
  const check = async (...more) => {
    try {
      return {
        code: 0,
        out: (await run(BIN, ["gateway", "check", "--json", ...more], { env })).stdout,
      };
    } catch (e) {
      return { code: e.code, out: e.stdout };
    }
  };
  const up = (r) => JSON.parse(r.out).find((x) => x.provider === "up");
  assert.equal(up(await check()).completion, undefined);
  assert.equal(g.asked.length, 0);
  assert.equal(up(await check("--strict")).completion, "ok");
  assert.equal(g.asked[0].body.max_tokens, 16);
  const bad = await check("--strict");
  assert.equal(bad.code, 1);
  assert.equal(up(bad).completion, "failed");
  assert.match(up(bad).error, /429: used up/u);
});

// omp keeps a connection idle for 255 s. We cut none while a model is still at
// work; this holds one past the 30 s we give a request that is being sent.
test("the gateway waits for a model that says nothing for a while", async (t) => {
  const pause = () => new Promise((r) => setTimeout(r, 35_000));
  const g = await far(t, [{ say: "at last", meanwhile: pause }]);
  const r = await g.ask("/v1/chat/completions", {
    model: "up/m",
    messages: [{ role: "user", content: "think" }],
  });
  assert.equal(r.status, 200, r.text);
  assert.equal(r.json.choices[0].message.content, "at last");
});
