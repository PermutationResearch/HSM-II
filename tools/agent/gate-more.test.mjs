// What the broker's and gateway's callers are told and may not do, and the
// flags of `bench` and `skill` that no other test turns.
import assert from "node:assert/strict";
import { execFile, spawn } from "node:child_process";
import { once } from "node:events";
import { mkdirSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, lab } from "./chat-bench.mjs";

const run = (env, ...words) =>
  new Promise((done) =>
    execFile(BIN, words, { env }, (error, out, err) => done({ code: error?.code ?? 0, out, err })),
  );

async function listen(t, answer) {
  const server = createServer(answer).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => {
    server.closeAllConnections();
    server.close();
  });
  return `http://127.0.0.1:${server.address().port}`;
}

async function serve(t, env, what, ...more) {
  const child = spawn(BIN, [what, "serve", "--bind", "127.0.0.1:0", ...more], { env });
  t.after(() => child.kill());
  let log = "";
  child.stderr.on("data", (x) => (log += x));
  const [first] = await once(child.stdout, "data");
  return { url: /http:\S+/u.exec(String(first))[0], log: () => log };
}

async function until(done) {
  for (let k = 0; k < 200 && !done(); k++) await new Promise((r) => setTimeout(r, 25));
  assert.ok(done());
}

test("a server behind a proxy logs the caller it names, and only when told to", async (t) => {
  const l = await lab(t, []);
  for (const what of ["broker", "gateway"]) {
    const token = (await run(l.env, what, "token")).out.trim();
    const headers = {
      authorization: `Bearer ${token}`,
      "x-forwarded-for": "203.0.113.9, 10.0.0.1",
    };
    for (const trusted of [true, false]) {
      const more = trusted ? ["--trust-proxy-headers"] : [];
      const s = await serve(t, l.env, what, ...more);
      await fetch(`${s.url}/v1/usage`, { headers });
      await until(() => s.log().includes("/v1/usage"));
      assert.equal(s.log().includes("203.0.113.9 "), trusted, s.log());
    }
  }
});

test("the gateway refuses its token where it would be logged", async (t) => {
  const l = await lab(t, []);
  const token = (await run(l.env, "gateway", "token")).out.trim();
  const s = await serve(t, l.env, "gateway");
  const ask = (path, more = {}) =>
    fetch(`${s.url}${path}`, { headers: { authorization: `Bearer ${token}`, ...more } });
  assert.equal((await ask("/v1/models")).status, 200);
  assert.equal((await ask(`/v1/models?key=${token}`)).status, 400);
  assert.equal((await ask("/v1/models", { "x-forwarded-for": token })).status, 400);
  assert.equal((await ask("/v1/models", { "x-agent-version": `v ${token}` })).status, 400);
});

test("a client waits for a broker that is starting, and says when its version differs", async (t) => {
  const l = await lab(t, []);
  let asked = 0;
  const url = await listen(t, (req, res) => {
    res.setHeader("OMP-Auth-Broker-Version", "9.9.9");
    if (++asked === 1) return res.writeHead(503).end("starting");
    res.end(JSON.stringify({ generation: 1, generatedAt: Date.now(), credentials: [] }));
  });
  const env = {
    ...l.env,
    AGENT_BROKER_URL: url,
    AGENT_BROKER_TOKEN: "t",
    AGENT_BROKER_SNAPSHOT_TTL_MS: "0",
  };
  const r = await run(env, "key", "list");
  assert.equal(r.code, 0, r.err);
  assert.match(r.err, /Waiting for auth broker at http/u);
  assert.equal(r.err.match(/is version 9\.9\.9, this program/gu).length, 1, r.err);
});

test("bench takes a prompt, a beginning of one's own, a tier and the detailed runs", async (t) => {
  const l = await lab(t, []);
  const seen = [];
  const url = await listen(t, async (req, res) => {
    seen.push(JSON.parse(Buffer.concat(await req.toArray()).toString()));
    res.writeHead(200, { "content-type": "text/event-stream" });
    const usage = { prompt_tokens: 100, completion_tokens: 5 };
    res.end(
      `data: ${JSON.stringify({ choices: [{ index: 0, delta: { content: "ok" } }], usage })}\n\ndata: [DONE]\n\n`,
    );
  });
  const bench = async (...words) => {
    seen.length = 0;
    const r = await run(l.env, "bench", "m", "--url", `${url}/v1`, "--runs", "1", ...words);
    assert.equal(r.code, 0, r.err + r.out);
    return JSON.stringify(seen);
  };
  assert.match(await bench("--prompt", "PING-7", "--service-tier", "priority"), /PING-7/u);
  assert.equal(seen[0].service_tier, "priority");
  const file = join(l.root, "prefix.txt");
  writeFileSync(file, "BEGINNING-9 ".repeat(20));
  assert.match(await bench("--cache", "--cache-prefix-file", file), /BEGINNING-9/u);
  assert.ok((await bench("--profile", "prefill", "--prefill-bytes", "9000")).length > 9000);
  await bench("--detailed", "--par", "2");
  assert.ok(seen.length >= 3, `${seen.length} requests`);
});

test("skill list --json names each skill", async (t) => {
  const l = await lab(t, []);
  const folder = join(l.env.AGENT_CONFIG, "skills", "deploy");
  mkdirSync(folder, { recursive: true });
  writeFileSync(
    join(folder, "SKILL.md"),
    "---\nname: deploy\ndescription: Putting it live\n---\nSteps.\n",
  );
  const r = await run(l.env, "skill", "list", "--json");
  assert.ok(
    JSON.parse(r.out).some((s) => s.name === "deploy"),
    r.out + r.err,
  );
});
