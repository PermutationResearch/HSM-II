// Keys and accounts: what `token`, `models`, `key list` and `bench` do with them.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { createHash } from "node:crypto";
import { once } from "node:events";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import { test } from "node:test";
import { promisify } from "node:util";
import { BIN, lab } from "./chat-bench.mjs";

// Not the blocking kind: the stand-in model server lives in this process.
const run = promisify(execFile);

/** A lab whose provider `p` has a key in the environment and two stored accounts. */
async function held(t, steps) {
  const l = await lab(t, steps);
  const env = { ...l.env, AGENT_KEYCHAIN: join(import.meta.dirname, "keychain-bench.pl") };
  delete env.AGENT_API_KEY;
  env.HELD = "k-env-1";
  mkdirSync(env.AGENT_CONFIG, { recursive: true });
  const provider = { url: l.url, key_env: "HELD", accounts: ["a", "b"] };
  writeFileSync(
    join(env.AGENT_CONFIG, "config.json"),
    JSON.stringify({ providers: { p: provider } }),
  );
  const host = new URL(l.url).host;
  writeFileSync(
    join(env.AGENT_CONFIG, "bench-keychain"),
    `agent-chat/${host}#a\tk-a\nagent-chat/${host}#b\tk-b\n`,
  );
  const agent = async (...more) => (await run(BIN, more, { env })).stdout;
  const log = () => readFileSync(join(env.AGENT_CONFIG, "bench-keychain.log"), "utf8").trim();
  return { ...l, env, agent, log };
}

test("token says when there is no such provider, and prints the key that is asked for", async (t) => {
  const g = await held(t, []);
  assert.equal(await g.agent("token", "p"), "k-env-1\n");
  assert.equal(await g.agent("token", "p", "--force-refresh", "--raw"), "k-env-1\n");
  assert.equal(await g.agent("token", "p", "--account", "3"), "k-b\n");
  assert.match(await g.agent("token", "p", "--list"), /^2 {2}a /mu);
  await assert.rejects(g.agent("token", "nobody"), /there is no provider nobody/u);
});

test("models and key list ask the keychain for a listing once", async (t) => {
  const g = await held(t, []);
  await g.agent("key", "list");
  assert.equal(g.log(), "dump-keychain");
  await g.agent("models", "p");
  const asked = g.log().split("\n").slice(1);
  assert.equal(asked[0], "dump-keychain");
  // After the listing, only the two accounts that are there are read.
  assert.ok(asked.length <= 5, asked.join(" "));
});

test("bench --account asks with that key, and --cache-pairs runs that many pairs", async (t) => {
  const g = await held(t, [{ say: "a" }, { say: "b" }, { say: "c" }, { say: "d" }, { say: "e" }]);
  await g.agent("bench", "p/m", "--url", g.url, "--account", "2", "--runs", "1");
  assert.equal(g.asked[0].auth, "Bearer k-a");
  const pairs = ["--cache", "--cache-pairs", "2", "--cache-concurrency", "2", "--json"];
  const out = await g.agent(
    "bench",
    "p/m",
    "--url",
    g.url,
    ...pairs,
    "--cache-prefix-bytes",
    "200",
  );
  assert.deepEqual(
    JSON.parse(out)
      .map((s) => s.work)
      .sort(),
    ["cold", "cold", "warm", "warm"],
  );
  await assert.rejects(g.agent("bench", "p/m", "--url", g.url, "--account", "9"));
});

test("usage accounts, --redact and invalidate", async (t) => {
  const g = await held(t, []);
  // A server that is not this computer, so that its accounts are listed.
  const provider = { url: "https://far.test/v1", accounts: ["alice", "albert"] };
  writeFileSync(
    join(g.env.AGENT_CONFIG, "config.json"),
    JSON.stringify({ providers: { far: provider } }),
  );
  writeFileSync(
    join(g.env.AGENT_CONFIG, "bench-keychain"),
    "agent-chat/far.test#alice\tk-1\nagent-chat/far.test#albert\tk-2\n",
  );
  const all = JSON.parse(await g.agent("usage", "accounts", "-p", "far", "--json"));
  assert.deepEqual(
    all.map((a) => [a.identityKey, a.from]),
    [
      ["alice", "stored"],
      ["albert", "stored"],
    ],
  );
  const short = await g.agent("usage", "accounts", "--provider", "far", "--redact");
  assert.match(short, /ali… {2}\(stored\)/u);
  assert.doesNotMatch(short, /alice|k-1/u);
  assert.match(await g.agent("usage", "invalidate", "far"), /asked for anew/u);
  await assert.rejects(g.agent("usage", "reset"), /ChatGPT's private service/u);
});

test("a key whose account is not ASCII is found in the listing, and a locked keychain is asked per key", async (t) => {
  const g = await held(t, []);
  const provider = { url: "https://far.test/v1", accounts: ["wörk"] };
  writeFileSync(
    join(g.env.AGENT_CONFIG, "config.json"),
    JSON.stringify({ providers: { far: provider } }),
  );
  writeFileSync(join(g.env.AGENT_CONFIG, "bench-keychain"), "agent-chat/far.test#wörk\tk-1\n");
  assert.match(await g.agent("key", "list"), /^far: the keychain, as wörk$/mu);
  writeFileSync(join(g.env.AGENT_CONFIG, "bench-keychain-locked"), "");
  assert.match(await g.agent("key", "list"), /^far: the keychain, as wörk$/mu);
  assert.match(g.log(), /find-generic-password/u);
});

test("bench --account on a used-up key says no other was tried", async (t) => {
  const used = { status: 402, body: '{"error":{"message":"insufficient_quota"}}' };
  const g = await held(t, Array(12).fill(used));
  await assert.rejects(
    g.agent("bench", "p/m", "--url", g.url, "--account", "2", "--runs", "1"),
    (e) => /--account 2 holds to that key; no other was tried/u.test(e.stdout),
  );
  assert.ok(g.asked.every((a) => a.auth === "Bearer k-a"));
});

test("task.agent_account_pools holds a helper to its stored accounts", async (t) => {
  const step = (body) => {
    const rounds = body.messages.filter((m) => m.role === "assistant").length;
    if (!body.messages[1].content.startsWith("go")) return { say: "found it" };
    if (rounds === 1) return { calls: [["wait", {}]] };
    if (rounds > 1) return { say: "All done." };
    const task = { context: "Count.", tasks: [{ name: "Look", agent: "scout", task: "two" }] };
    return { calls: [["task", task]] };
  };
  const g = await held(t, Array(8).fill(step));
  const file = join(g.env.AGENT_CONFIG, "config.json");
  const config = JSON.parse(readFileSync(file, "utf8"));
  config.task = { agent_account_pools: { scout: { p: ["b"] } } };
  writeFileSync(file, JSON.stringify(config));
  const words = ["chat", "--fleeting", "--helpers", "2", "--model", "p/m", "--say", "go", g.src];
  const chat = run(BIN, words, { env: g.env });
  chat.child.stdin.end();
  await chat;
  const helpers = g.asked.filter((a) => !a.body.messages[1].content.startsWith("go"));
  assert.ok(helpers.length > 0);
  assert.deepEqual([...new Set(helpers.map((a) => a.auth))], ["Bearer k-b"]);
});

// A stand-in for OpenRouter's published PKCE flow, and for the person's browser.
test("login openrouter gets a key with PKCE and keeps it", async (t) => {
  const g = await held(t, []);
  const traded = [];
  const server = createServer(async (req, res) => {
    const body = JSON.parse(Buffer.concat(await req.toArray()).toString());
    traded.push({ url: req.url, body });
    res.end(JSON.stringify({ key: "or-signed-in" }));
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => server.close());
  const url = `http://127.0.0.1:${server.address().port}/api/v1`;
  writeFileSync(
    join(g.env.AGENT_CONFIG, "config.json"),
    JSON.stringify({ providers: { openrouter: { url } } }),
  );
  const seen = join(g.root, "page");
  // An opener that is the browser itself: it follows the page and never returns.
  const browser = join(g.root, "browser.mjs");
  writeFileSync(
    browser,
    `#!${process.execPath}
import { writeFileSync } from "node:fs";
const page = new URL(process.argv[2]);
writeFileSync(${JSON.stringify(seen)}, page.href);
const back = new URL(page.searchParams.get("callback_url"));
back.hostname = "127.0.0.1";
back.search = "?code=c-1&state=" + page.searchParams.get("state");
await fetch(back);
writeFileSync(${JSON.stringify(join(g.root, "pid"))}, String(process.pid));
setInterval(() => {}, 1000);
`,
    { mode: 0o755 },
  );
  t.after(() => {
    try {
      process.kill(Number(readFileSync(join(g.root, "pid"), "utf8")));
    } catch {}
  });
  const env = { ...g.env, BROWSER: browser };
  const { stdout } = await run(BIN, ["login", "openrouter"], { env });
  assert.match(stdout, /signed in to openrouter/);
  const page = new URL(readFileSync(seen, "utf8"));
  assert.equal(page.pathname, "/auth");
  assert.equal(page.searchParams.get("code_challenge_method"), "S256");
  assert.match(page.searchParams.get("callback_url"), /^http:\/\/localhost:\d+\/callback$/);
  const [{ url: path, body }] = traded;
  assert.equal(path, "/api/v1/auth/keys");
  assert.equal(body.code, "c-1");
  assert.equal(
    createHash("sha256").update(body.code_verifier).digest("base64url"),
    page.searchParams.get("code_challenge"),
  );
  // A server on this computer is never sent a stored key, so the store is read.
  assert.match(
    readFileSync(join(g.env.AGENT_CONFIG, "bench-keychain"), "utf8"),
    new RegExp(`^agent-chat/127\\.0\\.0\\.1:${server.address().port}\\tor-signed-in$`, "m"),
  );
});

for (const registered of [false, true]) {
  const title = registered
    ? "public-client OAuth uses the configured issuer and scopes without dynamic registration"
    : "provider OAuth uses PKCE, refreshes the subscription, and signs out";
  test(title, { timeout: 30000 }, async (t) => {
    const g = await held(t, []);
    const grants = [];
    const requests = [];
    let redirected = false;
    let registrations = 0;
    let mismatch = false;
    const server = createServer(async (req, res) => {
      const json = (body) =>
        res.writeHead(200, { "Content-Type": "application/json" }).end(JSON.stringify(body));
      if (req.url === "/.well-known/oauth-protected-resource/v1")
        return json({ authorization_servers: [base], scopes_supported: ["inference"] });
      if (req.url === "/.well-known/oauth-authorization-server" + (registered ? "/tenant" : ""))
        return json({
          issuer: mismatch ? base + "/another" : issuer,
          authorization_endpoint: base + "/authorize",
          token_endpoint: base + "/token",
          registration_endpoint: base + "/register",
        });
      if (req.url === "/register") {
        registrations++;
        return json({ client_id: "fixture" });
      }
      if (req.url === "/token") {
        grants.push(
          Object.fromEntries(
            new URLSearchParams((await req.setEncoding("utf8").toArray()).join("")),
          ),
        );
        if (grants.length === 5) return json({ access_token: "expired", expires_in: 0 });
        if (grants.length === 4)
          return res.writeHead(307, { location: base + "/unexpected" }).end("renew-3");
        return json({
          access_token: "session-" + grants.length,
          refresh_token: "renew-" + grants.length,
          expires_in: grants.length === 1 ? 1 : 3600,
        });
      }
      if (req.url === "/unexpected") redirected = true;
      if (req.url === "/v1/models") {
        requests.push(req.headers.authorization);
        return json({ data: [{ id: "fixture" }] });
      }
      res.writeHead(404).end();
    }).listen(0, "127.0.0.1");
    await once(server, "listening");
    t.after(() => server.close());
    const base = "http://127.0.0.1:" + server.address().port;
    const issuer = base + (registered ? "/tenant" : "");
    const client = { issuer, client_id: "fixture-native", scope: "inference offline_access" };
    const grant = { url: base + "/v1", oauth: registered ? client : true };
    writeFileSync(
      join(g.env.AGENT_CONFIG, "config.json"),
      JSON.stringify({ providers: { plan: grant, other: grant } }),
    );
    const page = join(g.root, "page");
    g.env.AGENT_SIGNIN_PORT = "0";
    g.env.BROWSER = join(g.root, "browser");
    writeFileSync(
      g.env.BROWSER,
      `#!${process.execPath}
const url=new URL(process.argv[2]);
require("node:fs").writeFileSync(${JSON.stringify(page)},url.href);
const callback=new URL(url.searchParams.get("redirect_uri"));
callback.searchParams.set("code","fixture-code");
callback.searchParams.set("state",url.searchParams.get("state"));
fetch(callback);
`,
      { mode: 0o755 },
    );
    assert.match(await g.agent("login", "plan"), /signed in to plan/);
    const url = new URL(readFileSync(page, "utf8"));
    assert.equal(registrations, registered ? 0 : 1);
    assert.equal(url.searchParams.get("client_id"), registered ? client.client_id : "fixture");
    assert.equal(url.searchParams.get("scope"), registered ? client.scope : "inference");
    assert.equal(url.searchParams.get("resource"), registered ? null : grant.url);
    assert.equal(url.searchParams.get("code_challenge_method"), "S256");
    assert.equal(
      createHash("sha256").update(grants[0].code_verifier).digest("base64url"),
      url.searchParams.get("code_challenge"),
    );
    assert.equal(grants[0].code, "fixture-code");
    assert.equal(grants[0].resource, registered ? undefined : grant.url);
    assert.equal(await g.agent("token", "plan"), "session-2\n");
    assert.equal(grants[1].refresh_token, "renew-1");
    for (const form of grants) {
      assert.equal(form.client_id, registered ? client.client_id : "fixture");
      assert.equal(form.client_secret, undefined);
      assert.equal(form.resource, registered ? undefined : grant.url);
    }
    await g.agent("models", "plan");
    assert.deepEqual(requests, ["Bearer session-2"]);
    assert.equal(await g.agent("token", "plan", "--force-refresh"), "session-3\n");
    assert.equal(grants[2].refresh_token, "renew-2");
    await assert.rejects(g.agent("token", "plan", "--force-refresh"), (error) => {
      assert.match(error.stderr, /no sign-in/);
      assert.doesNotMatch(error.stderr, /renew-3/);
      return true;
    });
    assert.equal(redirected, false);
    assert.equal(await g.agent("token", "plan"), "session-3\n");
    await assert.rejects(g.agent("token", "other"), /sign in first/);
    if (registered) {
      const configure = (oauth) =>
        writeFileSync(
          join(g.env.AGENT_CONFIG, "config.json"),
          JSON.stringify({ providers: { plan: { ...grant, oauth } } }),
        );
      for (const change of [{ client_id: "different" }, { scope: "another" }, { issuer: base }]) {
        configure({ ...client, ...change });
        await assert.rejects(g.agent("token", "plan"), /sign in first/);
      }
      configure({ ...client, client_secret: "fixture-only" });
      await assert.rejects(g.agent("login", "plan"), /without a client secret/);
      configure(client);
    }
    mismatch = true;
    await assert.rejects(g.agent("login", "plan"), /does not match the configured issuer/);
    assert.equal(await g.agent("token", "plan"), "session-3\n");
    assert.equal(grants.length, 4);
    assert.equal(registrations, registered ? 0 : 1);
    assert.match(await g.agent("logout", "plan"), /signed out/);
    await assert.rejects(g.agent("token", "plan"), /sign in first/);

    // A short-lived grant need not include a refresh token.
    mismatch = false;
    await g.agent("login", "plan");
    await assert.rejects(g.agent("token", "plan"), /sign in first/);
    await assert.rejects(g.agent("token", "plan", "--force-refresh"), /sign in first/);
    await assert.rejects(g.agent("models", "plan"), /no server answered/);
    assert.equal(grants.length, 5);
    assert.deepEqual(requests, ["Bearer session-2"]);
  });
}

test(
  "device subscriptions poll locally, preserve consent on refusal and sign out",
  { timeout: 20000 },
  async (t) => {
    const g = await held(t, []);
    let polls = 0;
    const server = createServer(async (req, res) => {
      const reply = (obj) => res.end(JSON.stringify(obj));
      if (req.url === "/.well-known/oauth-authorization-server")
        return reply({
          issuer,
          device_authorization_endpoint: issuer + "/link",
          token_endpoint: issuer + "/token",
        });
      const form = new URLSearchParams((await req.setEncoding("utf8").toArray()).join(""));
      assert.equal(form.get("client_id"), "public");
      if (req.url === "/link") {
        assert.equal(form.get("scope"), "plan read");
        return reply({
          device_code: "device&secret",
          user_code: "ABCD",
          verification_uri: issuer,
          interval: 1,
          expires_in: 30,
        });
      }
      assert.equal(req.url, "/token");
      assert.equal(form.get("device_code"), "device&secret");
      assert.equal(form.get("grant_type"), "urn:ietf:params:oauth:grant-type:device_code");
      polls++;
      if (polls === 1) return reply({ error: "authorization_pending" });
      if (polls === 2) return reply({ access_token: "local-only", expires_in: 900 });
      reply({ error: "access_denied", error_description: "device&secret" });
    }).listen(0, "127.0.0.1");
    await once(server, "listening");
    t.after(() => server.close());
    const issuer = "http://127.0.0.1:" + server.address().port;
    const oauth = { issuer, client_id: "public", scope: "plan read", flow: "device" };
    writeFileSync(
      join(g.env.AGENT_CONFIG, "config.json"),
      JSON.stringify({ providers: { plan: { url: issuer + "/v1", oauth } } }),
    );
    const login = await run(BIN, ["login", "plan"], { env: g.env });
    assert.match(login.stderr, /ABCD/);
    assert.doesNotMatch(login.stderr + login.stdout, /device&secret|local-only/);
    await assert.rejects(g.agent("login", "plan"), (e) => {
      assert.match(e.stderr, /refused/);
      assert.doesNotMatch(e.stderr, /device&secret/);
      return true;
    });
    assert.equal(await g.agent("token", "plan"), "local-only\n");
    await g.agent("logout", "plan");
    await assert.rejects(g.agent("token", "plan"), /sign in first/);
    assert.equal(polls, 3);
  },
);
