// Sleep held off, limits on requests at once, kept refusals and declined requests.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createServer } from "node:http";
import { existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, PTY, lab } from "./chat-bench.mjs";

const settings = (l, value) => {
  mkdirSync(l.env.AGENT_CONFIG, { recursive: true });
  writeFileSync(join(l.env.AGENT_CONFIG, "config.json"), JSON.stringify(value));
};

test("power.sleepPrevention holds off sleep for a turn, as far as it says", async (t) => {
  for (const [level, words] of [
    [undefined, /^-i -w \d+$/],
    ["system", /^-i -d -s -w \d+$/],
    ["off", null],
  ]) {
    const said = [];
    const l = await lab(t, [
      {
        say: "ok",
        meanwhile: async () => {
          const at = join(l.root, "awake");
          // It is started, not waited for, and a Mac looks at a new program first.
          for (let i = 0; words && i < 100 && !(existsSync(at) && readFileSync(at, "utf8")); i++)
            await new Promise((done) => setTimeout(done, 100));
          said.push(existsSync(at) && readFileSync(at, "utf8").trim());
        },
      },
    ]);
    mkdirSync(join(l.root, "bin"));
    writeFileSync(
      join(l.root, "bin/caffeinate"),
      `#!/bin/sh\necho "$@" > ${l.root}/awake\nexec sleep 30\n`,
      { mode: 0o755 },
    );
    l.env.PATH = `${join(l.root, "bin")}:${l.env.PATH}`;
    settings(l, { power: { sleepPrevention: level } });
    await l.pipe("go\n");
    if (words) assert.match(String(said[0]), words);
    else assert.equal(said[0], false);
  }
});

test("providers.maxInFlightRequests lets one request at a time through", async (t) => {
  let open = 0;
  let most = 0;
  const step = {
    say: "ok",
    // The answer waits, so that requests can overlap.
    meanwhile: async () => {
      most = Math.max(most, ++open);
      await new Promise((done) => setTimeout(done, 700));
      open--;
    },
  };
  for (const [name, providers, want] of [
    ["stand", {}, 2],
    ["stand", { maxInFlightRequests: { stand: 1 } }, 1],
    ["ollama-cloud", { "ollama-cloud": { maxConcurrency: 1 } }, 1],
  ]) {
    most = open = 0;
    const l = await lab(t, [
      { ...step, say: "a".repeat(600) },
      { ...step, say: "b".repeat(600) },
    ]);
    const own = { url: l.url, key_env: "AGENT_API_KEY" };
    settings(l, { providers: { ...providers, [name]: { ...providers[name], ...own } } });
    const one = () => {
      const child = spawn(BIN, ["chat", l.src, "--model", `${name}/m`], { env: l.env });
      let out = "";
      for (const x of [child.stdout, child.stderr])
        x.setEncoding("utf8").on("data", (d) => (out += d));
      child.stdin.end("go\n");
      return new Promise((done) => child.on("close", (code) => done(`exit ${code}: ${out}`)));
    };
    const said = await Promise.all([one(), one()]);
    assert.equal(most, want, said.join("\n"));
  }
});

test("providers.anthropic: a refusal is kept, and serverSideFallback false asks for none", async (t) => {
  const got = [];
  const events = [
    { type: "message_start", message: { usage: { input_tokens: 1 } } },
    {
      type: "message_delta",
      delta: { stop_reason: "refusal", stop_details: { category: "cyber" } },
      usage: { output_tokens: 1 },
    },
    { type: "message_stop" },
  ];
  const { createServer } = await import("node:http");
  const server = createServer(async (req, res) => {
    got.push(JSON.parse((await req.setEncoding("utf8").toArray()).join("")));
    res.writeHead(200, { "content-type": "text/event-stream" });
    res.end(events.map((e) => `event: ${e.type}\ndata: ${JSON.stringify(e)}\n\n`).join(""));
  }).listen(0, "127.0.0.1");
  await new Promise((done) => server.on("listening", done));
  t.after(() => server.close());
  const l = await lab(t, []);
  const url = `http://127.0.0.1:${server.address().port}/v1`;
  const ask = async (anthropic) => {
    got.length = 0;
    settings(l, { providers: { stand: { url, api: "anthropic" }, anthropic } });
    const child = spawn(BIN, ["chat", l.src, "--model", "stand/claude-opus-5-6"], { env: l.env });
    child.stdin.end("go\n");
    return (await child.stdout.setEncoding("utf8").toArray()).join("");
  };
  let out = await ask({});
  assert.equal(got[0].fallbacks, "default", out);
  assert.ok(!out.includes("request is kept"), out);
  out = await ask({ serverSideFallback: false, dumpRefusals: true });
  assert.equal(got[0].fallbacks, undefined, out);
  const folder = join(l.root, "state/refusals");
  const [file] = readdirSync(folder);
  assert.equal(
    JSON.parse(readFileSync(join(folder, file), "utf8")).request.model,
    "claude-opus-5-6",
  );
  assert.match(out, /request is kept in/);
});

test("providers.anthropic.cacheKeepalive asks again for the one-hour cache while idle", async (t) => {
  const got = [];
  const server = createServer(async (req, res) => {
    const body = JSON.parse((await req.setEncoding("utf8").toArray()).join(""));
    got.push(body);
    const usage = { input_tokens: 100, output_tokens: 1, cache_read_input_tokens: 90 };
    if (!body.stream)
      return res.end(JSON.stringify({ content: [{ type: "text", text: "." }], usage }));
    res.writeHead(200, { "content-type": "text/event-stream" });
    const events = [
      { type: "message_start", message: { usage } },
      { type: "content_block_start", index: 0, content_block: { type: "text", text: "" } },
      { type: "content_block_delta", index: 0, delta: { type: "text_delta", text: "Cached." } },
      { type: "content_block_stop", index: 0 },
      { type: "message_delta", delta: { stop_reason: "end_turn" }, usage },
      { type: "message_stop" },
    ];
    res.end(events.map((e) => `event: ${e.type}\ndata: ${JSON.stringify(e)}\n\n`).join(""));
  });
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  t.after(() => server.close());
  const l = await lab(t, []);
  const url = `http://127.0.0.1:${server.address().port}`;
  settings(l, {
    providers: { anthropic: { url, cacheKeepalive: true } },
    cache: { warmEvery: 1 },
  });
  l.env.ANTHROPIC_API_KEY = "k";
  const keys = JSON.stringify([
    ["/help", "hello\r"],
    ["Cached.", ""],
  ]);
  const words = ["chat", l.src, "--model", "anthropic/claude-sonnet-5"];
  const child = spawn("python3", ["-c", PTY, keys, BIN, ...words], {
    env: { ...l.env, TERM: "xterm-256color" },
    stdio: "ignore",
  });
  t.after(() => child.kill());
  for (let k = 0; k < 200 && got.length < 2; k++) await new Promise((r) => setTimeout(r, 50));
  assert.ok(got.length >= 2, String(got.length));
  assert.equal(got[0].cache_control.ttl, "1h");
  assert.equal(got[1].max_tokens, 1);
  assert.equal(got[1].stream, false);
  assert.deepEqual(got[1].messages, got[0].messages);
});
