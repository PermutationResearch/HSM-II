// The broker, and other computers that borrow from it: each is a folder of its
// own for settings and secrets.
import assert from "node:assert/strict";
import { execFile, execFileSync, spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { createServer as createSecure } from "node:https";
import { once } from "node:events";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, lab } from "./chat-bench.mjs";

const wait = (ms) => new Promise((r) => setTimeout(r, ms));
async function until(what, ms = 15_000) {
  const end = Date.now() + ms;
  for (;;) {
    const x = await what();
    if (x) return x;
    assert.ok(Date.now() < end, `never: ${what}`);
    await wait(50);
  }
}

/** A model server that takes some keys, with a sign-in and a balance. */
async function world(t) {
  const l = await lab(t, []);
  const seen = { keys: [], refreshes: 0, observed: [], balances: 0 };
  const used = new Set();
  const dead = { now: false };
  const answer = async (req, res) => {
    const body = Buffer.concat(await req.toArray()).toString();
    const key = req.headers.authorization?.replace("Bearer ", "");
    if (req.url === "/token") {
      seen.refreshes++;
      if (dead.now)
        return res
          .writeHead(400)
          .end('{"error":"invalid_grant","error_description":"it was revoked"}');
      const n = seen.refreshes;
      return res.end(
        JSON.stringify({ access_token: `a${n}`, refresh_token: `r${n}`, expires_in: 3600 }),
      );
    }
    if (req.url === "/v1/key") {
      seen.balances++;
      return res.end('{"data":{"usage":2.5,"limit":10,"limit_remaining":7.5}}');
    }
    seen.keys.push(key);
    if (used.has(key)) return res.writeHead(429).end('{"error":{"message":"slow down"}}');
    if (req.url.endsWith("/models")) return res.end('{"data":[{"id":"m"}]}');
    const live = JSON.parse(body).stream;
    const usage = { prompt_tokens: 100, completion_tokens: 7 };
    const message = { role: "assistant", content: "hello" };
    if (!live) return res.end(JSON.stringify({ choices: [{ message }], usage }));
    res.end(
      `data: ${JSON.stringify({ choices: [{ index: 0, delta: message }], usage })}\n\ndata: [DONE]\n\n`,
    );
  };
  const pem = ["key", "cert"].map((x) => join(l.root, `${x}.pem`));
  execFileSync(
    "openssl",
    ["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2", "-subj", "/CN=far.test"].concat(
      ["-keyout", pem[0], "-out", pem[1]],
    ),
    { stdio: "ignore" },
  );
  const [key, cert] = pem.map((f) => readFileSync(f));
  const ports = [];
  for (const server of [createServer(answer), createSecure({ key, cert }, answer)]) {
    server.listen(0, "127.0.0.1");
    await once(server, "listening");
    t.after(() => {
      server.closeAllConnections();
      server.close();
    });
    ports.push(server.address().port);
  }
  const [port, secure] = ports;
  /** A computer. */
  const machine = (name, config = {}) => {
    const home = join(l.root, name);
    mkdirSync(join(home, "config"), { recursive: true });
    const env = {
      ...l.env,
      HOME: home,
      AGENT_CONFIG: join(home, "config"),
      AGENT_STATE: join(home, "state"),
    };
    for (const k of Object.keys(env)) if (/_KEY$|TOKEN$/u.test(k)) delete env[k];
    const providers = { far: { url: "https://far.test/v1", usage: "openrouter" } };
    // For curl, far.test is the stand-in here.
    writeFileSync(
      join(home, ".curlrc"),
      `insecure\nconnect-to = "far.test:443:127.0.0.1:${secure}"\n`,
    );
    writeFileSync(join(home, "config", "config.json"), JSON.stringify({ providers, ...config }));
    const run = (words, input = "", more = {}) =>
      new Promise((done) => {
        const child = execFile(
          BIN,
          words,
          { env: { ...env, ...more }, cwd: l.src },
          (error, stdout, stderr) =>
            done({ code: error?.code ?? 0, out: stdout.trim(), err: stderr }),
        );
        child.stdin.end(input);
      });
    return { home, env, run };
  };
  return { ...l, seen, used, dead, machine, port };
}

async function serve(t, m, words = []) {
  const child = spawn(BIN, ["broker", "serve", "--bind", "127.0.0.1:0", ...words], { env: m.env });
  let log = "";
  child.stderr.on("data", (x) => (log += x));
  t.after(() => child.kill());
  const [first] = await once(child.stdout, "data");
  const url = /http:\S+/u.exec(String(first))[0];
  const token = (await m.run(["broker", "token"])).out;
  const ask = async (method, path, body, headers = {}) => {
    const r = await fetch(url + path, {
      method,
      headers: { authorization: `Bearer ${token}`, ...headers },
      body: body && JSON.stringify(body),
    });
    const text = await r.text();
    return { status: r.status, headers: r.headers, text, json: text && JSON.parse(text) };
  };
  return { url, token, ask, child, log: () => log };
}

const signed = (w, more = {}) => ({
  access_token: "a0",
  refresh_token: "r0",
  expires_at: Math.floor(Date.now() / 1000) + 3600,
  client_id: "me",
  token_endpoint: `http://127.0.0.1:${w.port}/token`,
  resource: "https://mcp.test/x",
  ...more,
});
const give = (w, more) => ({
  provider: "mcp:https://mcp.test/x",
  at: "https://mcp.test/x",
  credential: { type: "oauth", signed: signed(w, more) },
});

test("a key stored with the broker opens the server for another computer", async (t) => {
  const w = await world(t);
  const home = w.machine("home");
  const b = await serve(t, home);
  const other = w.machine("other", { broker: { url: b.url } });
  const env = { AGENT_BROKER_TOKEN: b.token };
  assert.equal((await other.run(["key", "add", "far"], "key-one\n", env)).code, 0);
  assert.equal((await other.run(["key", "add", "far", "work"], "key-two\n", env)).code, 0);
  assert.match((await other.run(["key", "list"], "", env)).out, /far: the broker/);
  // Neither the settings nor the secrets of the other computer hold it.
  const all = (dir) =>
    readdirSync(dir, { withFileTypes: true, recursive: true })
      .filter((e) => e.isFile())
      .map((e) => readFileSync(join(e.parentPath, e.name), "latin1"))
      .join("\n");
  assert.ok(!/key-one|key-two/u.test(all(other.home)));
  assert.ok(all(home.home).includes("key-one"));
  const { json } = await b.ask("GET", "/v1/snapshot");
  assert.deepEqual(
    json.credentials.map((c) => [c.provider, c.identityKey, c.credential.key]),
    [
      ["far", "default", "key-one"],
      ["far", "work", "key-two"],
    ],
  );
  const status = JSON.parse((await other.run(["broker", "status", "--json"], "", env)).out);
  assert.equal(status.ok, true);
  assert.equal((await other.run(["broker", "status"], "", { AGENT_BROKER_TOKEN: "no" })).code, 1);
  assert.equal((await other.run(["key", "remove", "far", "work"], "", env)).code, 0);
  assert.equal((await b.ask("GET", "/v1/snapshot")).json.credentials.length, 1);
  const off = (await b.ask("GET", "/v1/credentials/disabled")).json.credentials;
  assert.deepEqual(
    [off.length, off[0].cause, off[0].credential],
    [1, "removed by user", undefined],
  );
  assert.match(b.log(), / 127\.0\.0\.1 GET \/v1\/snapshot 200/);
});

test("nobody gets in without the token", async (t) => {
  const w = await world(t);
  const b = await serve(t, w.machine("home"));
  for (const path of ["/v1/snapshot", "/v1/usage", "/v1/credentials/disabled"]) {
    const r = await b.ask("GET", path, undefined, { authorization: "Bearer wrong" });
    assert.equal(r.status, 401);
  }
  assert.equal((await fetch(`${b.url}/v1/healthz`)).status, 200);
  assert.match(b.log(), /<unrouted> 401/);
});

test("omp's names for the broker and the gateway are taken", async (t) => {
  const w = await world(t);
  const { env } = w.machine("named");
  const run = (...a) => execFileSync(BIN, a, { env, encoding: "utf8" });
  for (const [theirs, ours] of [
    ["auth-broker", "broker"],
    ["auth-gateway", "gateway"],
  ])
    assert.equal(run(theirs, "token"), run(ours, "token"));
});

test("the snapshot waits for a change, and the stream tells what changed", async (t) => {
  const w = await world(t);
  const b = await serve(t, w.machine("home"));
  const first = await b.ask("GET", "/v1/snapshot");
  const tag = first.headers.get("etag");
  assert.equal(tag, `"${first.json.generation}"`);
  const still = await b.ask("GET", "/v1/snapshot?wait=300", undefined, {
    "if-none-match": `W/${tag}`,
  });
  assert.deepEqual([still.status, still.text], [304, ""]);
  const waiting = b.ask("GET", "/v1/snapshot?wait=20000", undefined, { "if-none-match": tag });
  const stop = new AbortController();
  const live = await fetch(`${b.url}/v1/snapshot/stream`, {
    headers: { authorization: `Bearer ${b.token}` },
    signal: stop.signal,
  });
  let heard = "";
  const reader = (async () => {
    try {
      for await (const x of live.body) heard += Buffer.from(x);
    } catch {}
  })();
  await until(() => heard.includes("event: snapshot"));
  const key = { provider: "far", credential: { type: "api_key", key: "k" } };
  const { id } = (await b.ask("POST", "/v1/credential", key)).json;
  const next = await waiting;
  assert.equal(next.status, 200);
  assert.ok(next.json.generation > first.json.generation);
  await until(() => heard.includes("event: entry"));
  await b.ask("POST", `/v1/credential/${id}/disable`, { cause: "test" });
  await until(() => heard.includes(`"id":"${id}"}`) && heard.includes("event: removed"));
  stop.abort();
  await reader;
});

test("the broker renews a sign-in once, before it runs out, and hides its secret", async (t) => {
  const w = await world(t);
  const b = await serve(t, w.machine("home"));
  const soon = Math.floor(Date.now() / 1000) + 30;
  const { id } = (await b.ask("POST", "/v1/credential", give(w, { expires_at: soon }))).json;
  const [one, two] = await Promise.all([
    b.ask("POST", `/v1/credential/${id}/refresh?reason=auth-recovery`),
    b.ask("POST", `/v1/credential/${id}/refresh?reason=auth-recovery`),
  ]);
  assert.equal(one.json.entry.credential.refresh, "__remote__");
  assert.ok(!(one.text + two.text).includes('"r1"'));
  const before = w.seen.refreshes;
  await b.ask("POST", `/v1/credential/${id}/refresh?reason=auth-recovery`);
  assert.equal(w.seen.refreshes, before);
  await b.ask("POST", `/v1/credential/${id}/refresh`);
  assert.equal(w.seen.refreshes, before + 1);
  // One that is refused for good is put away.
  w.dead.now = true;
  assert.equal((await b.ask("POST", `/v1/credential/${id}/refresh`)).status, 502);
  assert.equal((await b.ask("GET", "/v1/snapshot")).json.credentials.length, 0);
  const [off] = (await b.ask("GET", "/v1/credentials/disabled")).json.credentials;
  assert.match(off.cause, /invalid_grant/);
});

test("the sweep at the start renews what is about to run out", async (t) => {
  const w = await world(t);
  const home = w.machine("home");
  const first = await serve(t, home);
  await first.ask(
    "POST",
    "/v1/credential",
    give(w, { expires_at: Math.floor(Date.now() / 1000) + 200 }),
  );
  first.child.kill();
  await once(first.child, "close");
  assert.equal(w.seen.refreshes, 0);
  const b = await serve(t, home);
  await until(() => w.seen.refreshes === 1);
  const token = async () =>
    (await b.ask("GET", "/v1/snapshot")).json.credentials[0].credential.access;
  await until(async () => (await token()) === "a1");
});

test("token prints a sign-in the broker keeps, renewed on asking", async (t) => {
  const w = await world(t);
  const b = await serve(t, w.machine("home"));
  await b.ask("POST", "/v1/credential", give(w));
  const other = w.machine("other", { broker: { url: b.url } });
  const env = { AGENT_BROKER_TOKEN: b.token };
  const token = (...more) => other.run(["token", ...more], "", env);
  assert.equal((await token("https://mcp.test/x")).out.trim(), "a0");
  assert.equal((await token("mcp:https://mcp.test/x", "--force-refresh")).out.trim(), "a1");
  assert.match((await token("https://mcp.test/x", "--account", "2")).err, /there is one sign-in/);
  assert.match((await token("codex")).err, /kept by its maker's own program/);
});

test("a used-up key is blocked for all, and a pool hides accounts", async (t) => {
  const w = await world(t);
  const b = await serve(t, w.machine("home"));
  for (const [account, key] of [
    ["", "k1"],
    ["work", "k2"],
  ])
    await b.ask("POST", "/v1/credential", {
      provider: "far",
      account,
      credential: { type: "api_key", key },
    });
  const env = { AGENT_BROKER_TOKEN: b.token, AGENT_BROKER_SNAPSHOT_TTL_MS: "0" };
  const other = w.machine("other", { broker: { url: b.url } });
  const listed = async (more = {}) =>
    (await other.run(["key", "list"], "", { ...env, ...more })).out;
  const [one, two] = (await b.ask("GET", "/v1/snapshot")).json.credentials;
  const later = { blockedUntil: Date.now() + 60_000 };
  await b.ask("POST", `/v1/credential/${one.id}/block`, later);
  assert.match(await listed(), /the broker/);
  await b.ask("POST", `/v1/credential/${two.id}/block`, later);
  assert.doesNotMatch(await listed(), /the broker/);
  assert.equal(
    (await b.ask("GET", "/v1/snapshot")).json.credentials[0].blocks[0].blockScope,
    "shared",
  );
  await b.ask("DELETE", `/v1/credential/${one.id}/block`, {});
  await b.ask("DELETE", `/v1/credential/${two.id}/blocks`);
  assert.match(await listed(), /the broker/);
  const file = join(w.root, "pool.json");
  const pool = async (x) => {
    writeFileSync(file, typeof x === "string" ? x : JSON.stringify(x));
    return /the broker/u.test(await listed({ AGENT_BROKER_POOL_FILE: file }));
  };
  assert.equal(await pool({ far: false }), false);
  assert.equal(await pool({ far: ["work"] }), true);
  assert.equal(await pool({ far: ["nobody"] }), false);
  assert.equal(await pool({ far: { apiKeys: false } }), false);
  assert.equal(await pool({ "*": false }), false);
  assert.equal(await pool({ "*": false, far: true }), true);
  assert.equal(await pool("nonsense"), false);
  assert.equal(await pool({ far: { apikeys: true } }), false);
});

test("while the broker is away, what was seen last still serves", async (t) => {
  const w = await world(t);
  const b = await serve(t, w.machine("home"));
  await b.ask("POST", "/v1/credential", {
    provider: "far",
    credential: { type: "api_key", key: "k1" },
  });
  const env = { AGENT_BROKER_TOKEN: b.token };
  const other = w.machine("other", { broker: { url: b.url } });
  assert.match((await other.run(["key", "list"], "", env)).out, /the broker/);
  b.child.kill();
  await once(b.child, "close");
  assert.match((await other.run(["key", "list"], "", env)).out, /the broker/);
  // The file is worth nothing without the token.
  const open = await other.run(["broker", "status"], "", env);
  assert.match(open.out, /does not answer/);
});

test("migrate, import, logout and list", async (t) => {
  const w = await world(t);
  const home = w.machine("home");
  const b = await serve(t, home);
  const env = { AGENT_BROKER_TOKEN: b.token };
  const other = w.machine("other");
  assert.equal((await other.run(["key", "add", "far"], "mine\n")).code, 0);
  const set = { ...env, AGENT_BROKER_URL: b.url };
  const move = async (...more) =>
    JSON.parse(
      (await other.run(["broker", "migrate", "--from-local", "--json", ...more], "", set)).out,
    );
  assert.deepEqual((await move("--dry-run"))[0].moved, false);
  assert.equal((await b.ask("GET", "/v1/snapshot")).json.credentials.length, 0);
  assert.equal((await move())[0].moved, true);
  assert.match((await move())[0].why, /already/);
  const file = join(w.root, "keys.json");
  writeFileSync(file, JSON.stringify({ openrouter: "or-1", nobody: "x" }));
  const took = JSON.parse((await home.run(["broker", "import", file, "--json"])).out);
  assert.deepEqual(
    took.map((r) => r.imported),
    [true, false],
  );
  const dir = mkdtempSync(join(w.root, "import-"));
  writeFileSync(
    join(dir, "a.json"),
    '{"type":"claude","access_token":"x","email":"a@example.com"}',
  );
  writeFileSync(join(dir, "b.json"), '{"type":"codex","access_token":"y","disabled":true}');
  const two = JSON.parse(
    (await home.run(["broker", "import", dir, "--json", "--include-disabled"])).out,
  );
  assert.match(two.find((r) => r.provider === "anthropic").why, /subscription/);
  // A sign-in is named as omp names it, and left where its vendor keeps it.
  assert.match(two.find((r) => r.provider === "openai-codex").why, /agent login codex/);
  assert.match(two.find((r) => r.provider === "anthropic").why, /agent login claude/);
  assert.equal((await home.run(["broker", "logout", "openrouter"])).code, 0);
  // omp's shape, `[{id, name}]`, with the kept accounts beside each.
  const listed = JSON.parse((await home.run(["broker", "list", "--json"])).out);
  const openrouter = listed.find((p) => p.id === "openrouter");
  assert.equal(openrouter.name, "openrouter");
  assert.equal(openrouter.accounts[0].disabled, true);
  assert.match(
    (await home.run(["broker", "list"])).out,
    /^Available providers:\n[\s\S]*openrouter\n {4}/u,
  );
  const dry = await home.run(["broker", "login", "far", "--via", "me@host", "--dry-run"]);
  assert.match(
    dry.out,
    /^ssh -t -L 54600:127\.0\.0\.1:54600 -- me@host "AGENT_SIGNIN_PORT=54600 agent broker login 'far'"$/,
  );
});

test("login and logout with no provider ask which by number", async (t) => {
  const w = await world(t);
  const home = w.machine("home");
  const file = join(w.root, "keys.json");
  writeFileSync(file, JSON.stringify({ openrouter: "or-1" }));
  assert.equal((await home.run(["broker", "import", file])).code, 0);
  const login = await home.run(["broker", "login"], "99\n");
  assert.equal(login.code, 2, login.out);
  assert.match(login.err, /^\d+\) far$/mu);
  assert.match(login.err, /not one of the numbers/u);
  const out = await home.run(["broker", "logout"], "1\n");
  assert.equal(out.code, 0, out.err);
  assert.match(out.err, /^1\) openrouter$/mu);
  assert.equal(out.out, "1 put away");
  assert.match((await home.run(["broker", "logout"], "1\n")).err, /no provider to choose/u);
});

test("a key the broker stores but does not hand out stays on this computer", async (t) => {
  const w = await world(t);
  const asked = [];
  // A broker that takes the key and leaves it out of every snapshot.
  const deaf = createServer(async (req, res) => {
    await req.toArray();
    asked.push(`${req.method} ${req.url}`);
    res.end(req.method === "POST" ? '{"id":"c1"}' : '{"credentials":[]}');
  }).listen(0, "127.0.0.1");
  await once(deaf, "listening");
  t.after(() => {
    deaf.closeAllConnections();
    deaf.close();
  });
  const other = w.machine("other");
  const env = {
    AGENT_BROKER_URL: `http://127.0.0.1:${deaf.address().port}`,
    AGENT_BROKER_TOKEN: "t",
  };
  assert.equal((await other.run(["key", "add", "far"], "mine\n", env)).code, 0);
  assert.ok(asked.includes("POST /v1/credential"), asked.join());
  // Without the broker the key is still here.
  assert.match((await other.run(["key", "list"])).out, /^far\b/mu);
});

test("usage reported by others is kept apart, by who and since when", async (t) => {
  const w = await world(t);
  const b = await serve(t, w.machine("home"));
  const at = Math.floor(Date.now() / 1000);
  for (const who of ["a", "a", "b"])
    await b.ask("POST", "/v1/usage/observed", {
      at,
      place: "far",
      model: "m",
      sent: 10,
      got: 2,
      who,
    });
  const { clients } = (await b.ask("GET", "/v1/usage/clients")).json;
  assert.deepEqual(
    clients.map((c) => [c.client, c.requests, c.in]),
    [
      ["a", 2, 20],
      ["b", 1, 10],
    ],
  );
  assert.equal((await b.ask("GET", "/v1/usage/history?provider=far")).json.history.length, 3);
  assert.equal(
    (await b.ask("GET", `/v1/usage/history?sinceMs=${(at + 9) * 1000}`)).json.history.length,
    0,
  );
  assert.equal((await b.ask("POST", "/v1/usage/observed", { no: 1 })).status, 400);
});

test("a chat borrows the keys, reports the used-up one and what it used", async (t) => {
  const w = await world(t);
  const b = await serve(t, w.machine("home"));
  for (const [account, key] of [
    ["", "k1"],
    ["work", "k2"],
  ])
    await b.ask("POST", "/v1/credential", {
      provider: "far",
      account,
      credential: { type: "api_key", key },
    });
  const env = { AGENT_BROKER_TOKEN: b.token };
  const other = w.machine("other", { broker: { url: b.url } });
  w.used.add("k1");
  const said = await other.run(["chat", w.src, "--model", "far/m"], "say hi\n", env);
  assert.match(said.out, /hello/, said.err);
  assert.deepEqual([w.seen.keys[0], w.seen.keys.at(-1)], ["k1", "k2"]);
  const [one] = (await b.ask("GET", "/v1/snapshot")).json.credentials;
  assert.ok(one.blocks[0].blockedUntil > Date.now());
  const { clients } = (await b.ask("GET", "/v1/usage/clients")).json;
  assert.equal(clients[0].in, 100);
  // The next one does not try the used-up key again.
  w.seen.keys.length = 0;
  await other.run(["chat", w.src, "--model", "far/m"], "say hi\n", env);
  assert.deepEqual([...new Set(w.seen.keys)], ["k2"]);
});

test("what is left is asked of the server, and kept for five minutes", async (t) => {
  const w = await world(t);
  const home = w.machine("home");
  await home.run(["key", "add", "far"], "k1\n");
  const b = await serve(t, home);
  const { reports } = (await b.ask("GET", "/v1/usage")).json;
  assert.deepEqual(reports[0].limits, [
    { label: "credits", unit: "USD", used: 2.5, limit: 10, remaining: 7.5 },
  ]);
  await b.ask("GET", "/v1/usage");
  assert.equal(w.seen.balances, 1);
  await b.ask("POST", "/v1/usage/stale", {});
  await b.ask("GET", "/v1/usage?provider=far");
  assert.equal(w.seen.balances, 2);
  assert.match(
    (await home.run(["usage"])).out,
    /far credits: used 2.50 USD, limit 10.00 USD, remaining 7.50 USD/,
  );
});

test("the broker names its version, projects Codex meters, and answers 499 to who left", async (t) => {
  const w = await world(t);
  const b = await serve(t, w.machine("home"));
  await b.ask("POST", "/v1/credential", give(w));
  const first = await b.ask("GET", "/v1/snapshot");
  assert.ok(first.headers.get("omp-auth-broker-version"));
  const id = first.json.credentials[0].id;
  const until = Date.now() + 60_000;
  for (const blockScope of ["chat", "spark"]) {
    const res = await b.ask("POST", `/v1/credential/${id}/block`, {
      blockScope,
      blockedUntil: until,
    });
    assert.equal(res.status, 200);
  }
  const scopes = async (headers) => {
    const { json } = await b.ask("GET", "/v1/snapshot", undefined, headers);
    return json.credentials[0].blocks.map((x) => x.blockScope);
  };
  assert.deepEqual(await scopes({}), ["shared"]);
  assert.deepEqual(await scopes({ "omp-auth-broker-capabilities": "codex-meter-block-scopes" }), [
    "chat",
    "spark",
  ]);
  const now = await b.ask("GET", "/v1/snapshot");
  const gone = new AbortController();
  const waiting = fetch(`${b.url}/v1/snapshot?wait=30000`, {
    headers: {
      authorization: `Bearer ${b.token}`,
      "if-none-match": now.headers.get("etag"),
    },
    signal: gone.signal,
  }).catch(() => {});
  await wait(500);
  gone.abort();
  await waiting;
  await until499(() => b.log());
});

async function until499(log) {
  await until(() => /\b499\b/u.test(log()), 10_000);
}

test("serve waits for a sign-in being renewed before it ends", async (t) => {
  const w = await world(t);
  const home = w.machine("home");
  const b = await serve(t, home);
  const lock = join(home.env.AGENT_CONFIG, "signin-abc.lock");
  mkdirSync(lock);
  let code;
  b.child.on("exit", (x) => (code = x));
  b.child.kill("SIGTERM");
  await wait(1500);
  assert.equal(code, undefined, "it did not wait");
  rmSync(lock, { recursive: true });
  await until(() => code !== undefined, 10_000);
  assert.equal(code, 0);
});
