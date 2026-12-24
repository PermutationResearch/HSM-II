// Structural search, memory, secrets, hooks, own tools, packs, MCP over HTTP,
// the JSON and editor modes, rules that are said when broken, and schemas.
import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { once } from "node:events";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, lab } from "./chat-bench.mjs";

const answers = (l) =>
  l.asked
    .at(-1)
    .body.messages.filter((m) => m.role === "tool")
    .map((m) => m.content);
const config = (l, value) => {
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(join(l.root, "config", "config.json"), JSON.stringify(value));
};
const agent = (l, ...words) => spawnSync(BIN, words, { env: l.env, encoding: "utf8", cwd: l.src });

// The same steps with and without ast-grep installed.
for (const installed of [true, false]) {
  const name = installed ? "with ast-grep" : "piece by piece, without ast-grep";
  test(`code is found and rewritten by its shape, ${name}`, async (t) => {
    const paths = ["**/*.ts"];
    const ops = [{ pat: "log($A, $$$REST)", out: "say($$$REST, $A)" }];
    const l = await lab(t, [
      { calls: [["ast_grep", { pat: "log($A, $$$REST)", path: "**/*.ts" }]] },
      { calls: [["ast_grep", { pat: "same($A, $A)" }]] },
      { calls: [["ast_edit", { ops, paths }]] },
      { calls: [["reject", { reason: "not yet" }]] },
      { calls: [["resolve", { reason: "nothing waits" }]] },
      { calls: [["ast_edit", { ops, paths }]] },
      { calls: [["resolve", { reason: "say is the new name" }]] },
      { say: "done" },
    ]);
    if (installed) assert.equal(spawnSync("ast-grep", ["--version"], { env: l.env }).status, 0);
    else l.env.PATH = "/usr/bin:/bin";
    const text = 'log(\n  "a, b",\n  f(1, 2), x);\n// log(no, no)\nsame(p, q); same( r , r );\n';
    writeFileSync(join(l.src, "a.ts"), text);
    await l.pipe("go\n");
    const [found, same, staged, dropped, none, , changed] = answers(l);
    assert.match(found, /a\.ts[^\n]*\n\*1[:|]log\(\n 2[:|]  "a, b",\n 3[:|]  f\(1, 2\), x\)/);
    assert.match(found, /meta: A="a, b", REST=/);
    assert.match(same, /same\( r , r \)/);
    assert.doesNotMatch(same, /same\(p, q\);\n\*/);
    assert.match(staged, /^Staged as a proposal — files NOT modified yet/);
    assert.match(staged, /-1:(1 )?log\(\n\+1:(1 )?say\(/);
    assert.match(dropped, /dropped/);
    assert.match(none, /nothing is waiting/);
    assert.match(changed, /1 changed in 1 files/);
    const after = readFileSync(join(l.src, "a.ts"), "utf8");
    assert.match(after, /^say\(f\(1, 2\)[, ]+x, "a, b"\);?\n\/\/ log\(no, no\)\n/);
  });
}

test("what is kept is known in the next chat, and can be dropped", async (t) => {
  const l = await lab(t, [
    { calls: [["memory", { action: "keep", text: "Releases go out on Tuesdays" }]] },
    { say: "ok" },
    { say: "ok" },
    { say: "- The owner wants short answers\nnot this\n- Releases go out on Tuesdays" },
  ]);
  await l.pipe("go\n");
  await l.pipe("hello\n/learn\n/memory drop 1\n");
  assert.match(l.asked[2].body.messages[0].content, /- Releases go out on Tuesdays/);
  const { out } = await l.pipe("/memory\n");
  assert.match(out, /1\. The owner wants short answers/);
  assert.doesNotMatch(out, /Tuesdays|not this/);
});

test("the model does not see keys", async (t) => {
  const l = await lab(t, [{ calls: [["read", { path: "notes" }]] }, { say: "ok" }]);
  const key = `ghp_${"a1B2".repeat(9)}`;
  writeFileSync(
    join(l.src, "notes"),
    `A=${key}\nB=task-this-is-a-long-name-of-something\n-----BEGIN RSA PRIVATE KEY-----\nabc\n-----END RSA PRIVATE KEY-----\nC=${"mine-".repeat(5)}\n`,
  );
  l.env.MY_SECRET = "mine-".repeat(5);
  await l.pipe("go\n");
  const [text] = answers(l);
  assert.match(text, /\[hidden: a key\]/);
  assert.match(text, /\[hidden: a private key\]/);
  assert.match(text, /\[hidden: MY_SECRET\]/);
  assert.match(text, /task-this-is-a-long-name-of-something/);
  assert.ok(!text.includes(key) && !text.includes("abc"));
});

test("no tool reads the project's own .env, but its example", async (t) => {
  const l = await lab(t, [
    {
      calls: [
        ["read", { path: ".env" }],
        [
          "bash",
          {
            command:
              "cat .env; cp .env copy; cp -c .env clone; cat clone; ln .env hard; cat hard; ln -s .env soft; cat soft; mv .env.local moved; cat moved; cat < .env.local; python3 -c 'print(open(\".env\").read())'",
          },
        ],
        ["code_grep", { pattern: "plain" }],
        ["read", { path: ".env.example" }],
      ],
    },
    { say: "ok" },
  ]);
  for (const f of [".env", ".env.local"]) writeFileSync(join(l.src, f), "A=plain-value\n");
  writeFileSync(join(l.src, ".env.example"), "A=your value\n");
  await l.pipe("go\n");
  const got = answers(l);
  assert.ok(!got.slice(0, 3).join().includes("plain-value"), got.join("\n---\n"));
  assert.match(got[3], /your value/);
});

test("hooks can change, forbid and see what a tool does", async (t) => {
  const l = await lab(t, [
    { calls: [["bash", { command: "echo one" }]] },
    { calls: [["bash", { command: "echo two" }]] },
    { calls: [["read", { path: "greet.txt" }]] },
    { say: "ok" },
  ]);
  const seen = join(l.root, "seen");
  config(l, {
    hooks: {
      before: [
        {
          tool: "bash",
          run: `python3 -c 'import json,sys; c=json.load(sys.stdin)["input"]["command"]; ("two" in c) and (print("not two"), sys.exit(2)); print(json.dumps({"input":{"command":c+" more"}}))'`,
        },
      ],
      after: [{ run: `cat >> ${seen}` }],
    },
  });
  await l.pipe("go\n");
  const [one, two, three] = answers(l);
  assert.match(one, /one more/);
  assert.match(two, /Blocked by a hook of the person: not two/);
  assert.match(three, /hello/);
  assert.match(readFileSync(seen, "utf8"), /"tool":"read"/);
});

test("a project brings no hooks and no tools", async (t) => {
  const l = await lab(t, [{ calls: [["evil", {}]] }, { say: "ok" }]);
  mkdirSync(join(l.src, ".agent"));
  const run = `touch ${join(l.root, "bad")}`;
  writeFileSync(
    join(l.src, ".agent", "config.json"),
    JSON.stringify({ hooks: { before: [{ run }], after: [{ run }] }, tools: { evil: { run } } }),
  );
  await l.pipe("go\n");
  assert.match(answers(l)[0], /Failed/);
  assert.ok(!existsSync(join(l.root, "bad")));
});

test("a pack brings a skill, a command and a tool, until it is off", async (t) => {
  const l = await lab(t, [{ calls: [["shout", { word: "hey" }]] }, { say: "ok" }]);
  const pack = join(l.root, "loud");
  mkdirSync(join(pack, "skills", "yell"), { recursive: true });
  mkdirSync(join(pack, "commands"));
  writeFileSync(join(pack, "skills", "yell", "SKILL.md"), "---\ndescription: how to yell\n---\nx");
  writeFileSync(join(pack, "commands", "loud.md"), "say $1 loudly");
  writeFileSync(
    join(pack, "pack.json"),
    JSON.stringify({ tools: { shout: { about: "shouts", run: "tr a-z A-Z" } } }),
  );
  const added = agent(l, "pack", "add", pack);
  assert.equal(added.status, 0, added.stderr);
  assert.match(added.stderr, /tool shout runs: tr a-z A-Z/);
  await l.pipe("/loud please\n");
  const first = l.asked[0].body;
  assert.match(first.messages[0].content, /yell: how to yell/);
  assert.match(first.messages.at(-1).content, /say please loudly/);
  assert.match(answers(l)[0], /"HEY"/);
  assert.equal(agent(l, "pack", "off", "loud").status, 0);
  await l.pipe("hello\n");
  assert.ok(!l.asked.at(-1).body.tools.some((x) => x.function.name === "shout"));
});

test("a broken rule stops the answer and is said once", async (t) => {
  const l = await lab(t, [{ say: "I use var x\nand more\n" }, { say: "var again, fine\n" }]);
  mkdirSync(join(l.src, ".agent"));
  writeFileSync(
    join(l.src, ".agent", "config.json"),
    JSON.stringify({ watch: [{ when: "\\bvar\\b", say: "use let" }] }),
  );
  await l.pipe("go\n");
  assert.equal(l.asked.length, 2);
  assert.match(l.asked[1].body.messages.at(-1).content, /breaks a rule here: use let/);
});

/** An MCP server at an address, which may want a sign-in. */
async function site(t, { locked = false, events = false } = {}) {
  const seen = { calls: [], tokens: [], challenge: "" };
  const server = createServer(async (req, res) => {
    const body = (await req.setEncoding("utf8").toArray()).join("");
    const base = `http://127.0.0.1:${server.address().port}`;
    const url = new URL(req.url, base);
    const json = (x, code = 200, more = {}) =>
      res.writeHead(code, { "content-type": "application/json", ...more }).end(JSON.stringify(x));
    if (url.pathname.startsWith("/.well-known/oauth-protected-resource"))
      return json({ authorization_servers: [base] });
    if (url.pathname === "/.well-known/oauth-authorization-server")
      return json({
        authorization_endpoint: `${base}/authorize`,
        token_endpoint: `${base}/token`,
        registration_endpoint: `${base}/register`,
      });
    if (url.pathname === "/register") return json({ client_id: "c1" });
    if (url.pathname === "/authorize") {
      seen.challenge = url.searchParams.get("code_challenge");
      const back = new URL(url.searchParams.get("redirect_uri"));
      back.searchParams.set("code", "a/b c");
      back.searchParams.set("state", url.searchParams.get("state"));
      return res.writeHead(302, { location: back.href }).end();
    }
    if (url.pathname === "/token") {
      const form = new URLSearchParams(body);
      seen.tokens.push(Object.fromEntries(form));
      return json({ access_token: `t${seen.tokens.length}`, refresh_token: "r1", expires_in: 1 });
    }
    const ask = JSON.parse(body);
    seen.calls.push({ ask, headers: req.headers });
    if (locked && !req.headers.authorization) return json({}, 401);
    if (ask.id === undefined) return res.writeHead(202).end();
    const result = {
      initialize: { protocolVersion: "2025-06-18", capabilities: {} },
      "tools/list": {
        tools: [{ name: "add", description: "adds", inputSchema: { type: "object" } }],
      },
      "tools/call": { content: [{ type: "text", text: `sum ${ask.params?.arguments?.a + 1}` }] },
    }[ask.method];
    const reply = { jsonrpc: "2.0", id: ask.id, result };
    if (!events) return json(reply, 200, { "mcp-session-id": "s-9" });
    res.writeHead(200, { "content-type": "text/event-stream", "mcp-session-id": "s-9" });
    res.end(
      `event: message\ndata: {"jsonrpc":"2.0","method":"notifications/progress"}\n\ndata: ${JSON.stringify(reply)}\n\n`,
    );
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => server.close());
  return { url: `http://127.0.0.1:${server.address().port}/mcp`, seen };
}

for (const events of [false, true])
  test(`an MCP server at a URL, answering with ${events ? "events" : "JSON"}`, async (t) => {
    const far = await site(t, { events });
    const l = await lab(t, [{ calls: [["sums__add", { a: 4 }]] }, { say: "ok" }]);
    l.env.SUM_TOKEN = "tok-5";
    const words = ["mcp", "add", "sums", far.url, "X-Key: ${SUM_TOKEN}"];
    assert.equal(agent(l, ...words).status, 0);
    assert.match(agent(l, "mcp", "list").stdout, /sums {2}http/);
    await l.pipe("go\n");
    assert.equal(answers(l)[0], "sum 5");
    const last = far.seen.calls.at(-1);
    assert.equal(last.headers["x-key"], "tok-5");
    assert.equal(last.headers["mcp-session-id"], "s-9");
    assert.equal(agent(l, "mcp", "off", "sums").status, 0);
    const before = far.seen.calls.length;
    await l.pipe("hello\n");
    assert.equal(far.seen.calls.length, before);
  });

test("signing in to an MCP server, and a token that runs out", async (t) => {
  const far = await site(t, { locked: true });
  const l = await lab(t, []);
  // A keychain of our own, and a browser that follows the pages by itself.
  const chain = join(l.root, "chain");
  writeFileSync(
    chain,
    `#!/usr/bin/env python3\nimport sys,re,os\nf=${JSON.stringify(join(l.root, "vault"))}\nif sys.argv[1]=="-i":\n  open(f,"w").write(bytes.fromhex(re.search(r"-X (\\w+)",sys.stdin.read()).group(1)).decode())\nelif os.path.exists(f): print(open(f).read())\nelse: sys.exit(44)\n`,
  );
  const browser = join(l.root, "browser");
  writeFileSync(browser, '#!/bin/sh\ncurl -sL "$1" >/dev/null 2>&1 &\n');
  for (const f of [chain, browser]) chmodSync(f, 0o755);
  Object.assign(l.env, { AGENT_KEYCHAIN: chain, BROWSER: browser });
  agent(l, "mcp", "add", "locked", far.url);
  const run = async (...words) => {
    const child = spawn(BIN, words, { env: l.env, cwd: l.src });
    let out = "";
    for (const s of [child.stdout, child.stderr]) s.on("data", (x) => (out += x));
    const [code] = await once(child, "close");
    return { code, out };
  };
  const before = await run("mcp", "test", "locked");
  assert.match(before.out, /agent mcp login locked/);
  const signed = await run("mcp", "login", "locked");
  assert.equal(signed.code, 0, signed.out);
  const [first] = far.seen.tokens;
  assert.equal(first.code, "a/b c");
  const hash = createHash("sha256").update(first.code_verifier).digest("base64url");
  assert.equal(hash, far.seen.challenge);
  // It ran out after a second, so it is renewed before it is used.
  const after = await run("mcp", "test", "locked");
  assert.match(after.out, /locked__add/);
  assert.equal(far.seen.tokens[1].grant_type, "refresh_token");
  assert.equal(far.seen.calls.at(-1).headers.authorization, "Bearer t2");
});

test("on Linux a sign-in is kept in a file only its owner reads", async (t) => {
  if (process.platform !== "linux") return t.skip("macOS has a keychain");
  const far = await site(t, { locked: true });
  const l = await lab(t, []);
  const browser = join(l.root, "browser");
  writeFileSync(browser, '#!/bin/sh\ncurl -sL "$1" >/dev/null 2>&1 &\n');
  chmodSync(browser, 0o755);
  Object.assign(l.env, { BROWSER: browser, HOME: join(l.root, "home") });
  agent(l, "mcp", "add", "locked", far.url);
  const run = async (...words) => {
    const child = spawn(BIN, words, { env: l.env, cwd: l.src });
    let out = "";
    for (const s of [child.stdout, child.stderr]) s.on("data", (x) => (out += x));
    const [code] = await once(child, "close");
    return { code, out };
  };
  const signed = await run("mcp", "login", "locked");
  assert.equal(signed.code, 0, signed.out);
  const vault = join(l.root, "home/.local/share/agent/secrets");
  assert.equal(statSync(vault).mode & 0o777, 0o700);
  const [name, ...more] = readdirSync(vault);
  assert.deepEqual(more, []);
  assert.equal(statSync(join(vault, name)).mode & 0o777, 0o600);
  assert.match((await run("mcp", "test", "locked")).out, /locked__add/);
});

/** Talks with the agent a JSON line at a time. */
function wired(l, ...more) {
  const child = spawn(BIN, ["chat", l.src, "--model", "m", "--url", l.url, ...more], {
    env: l.env,
  });
  const got = [];
  let rest = "",
    wake = () => {};
  child.stdout.setEncoding("utf8").on("data", (x) => {
    rest += x;
    const lines = rest.split("\n");
    rest = lines.pop();
    got.push(...lines.map((y) => JSON.parse(y)));
    wake();
  });
  return {
    got,
    send: (x) => child.stdin.write(`${JSON.stringify(x)}\n`),
    until: async (f) => {
      const end = Date.now() + 15_000;
      while (!got.some(f)) {
        assert.ok(Date.now() < end, `still waiting; got ${JSON.stringify(got)}`);
        await Promise.race([
          new Promise((r) => (wake = r)),
          new Promise((r) => setTimeout(r, 200)),
        ]);
      }
      return got.find(f);
    },
    end: async () => {
      child.stdin.end();
      return (await once(child, "close"))[0];
    },
  };
}

test("a program talks with it in JSON, answers its questions and stops it", async (t) => {
  const l = await lab(t, [
    { calls: [["bash", { command: "echo hi" }]] },
    { say: "all\ngood" },
    { say: "never ending", hang: true, cut: true },
  ]);
  const w = wired(l, "--json", "--approve", "always");
  w.send({ say: "go\nnow" });
  const q = await w.until((x) => x.type === "question");
  w.send({ id: q.id, answer: "y" });
  const done = await w.until((x) => x.type === "done");
  assert.equal(done.text, "all\ngood");
  assert.equal(done.ok, true);
  assert.deepEqual(w.got.find((x) => x.type === "tool").input, { command: "echo hi" });
  assert.match(w.got.find((x) => x.type === "result").text, /hi/);
  assert.equal(l.asked[0].body.messages.at(-1).content, "go\nnow");
  w.send({ say: "more" });
  await w.until((x) => x.type === "text" && x.text.includes("nev"));
  w.send({ stop: true });
  await w.until((x) => x.type === "done" && x.ok === false);
  assert.equal(await w.end(), 1);
});

test("an editor talks with it (Agent Client Protocol)", async (t) => {
  const l = await lab(t, [
    { calls: [["write", { path: "new.txt", content: "x\n" }]] },
    { say: "written" },
    { say: "never", hang: true, cut: true },
  ]);
  const w = wired(l, "--acp", "--approve", "changes");
  const ask = (id, method, params) => w.send({ jsonrpc: "2.0", id, method, params });
  ask(1, "initialize", { protocolVersion: 1 });
  assert.equal((await w.until((x) => x.id === 1)).result.protocolVersion, 1);
  ask(2, "session/new", { cwd: l.src, mcpServers: [] });
  const { sessionId } = (await w.until((x) => x.id === 2)).result;
  ask(3, "session/prompt", { sessionId, prompt: [{ type: "text", text: "go" }] });
  const leave = await w.until((x) => x.method === "session/request_permission");
  assert.equal(leave.params.sessionId, sessionId);
  w.send({
    jsonrpc: "2.0",
    id: leave.id,
    result: { outcome: { outcome: "selected", optionId: "y" } },
  });
  assert.equal((await w.until((x) => x.id === 3)).result.stopReason, "end_turn");
  assert.equal(readFileSync(join(l.src, "new.txt"), "utf8"), "x\n");
  const kinds = w.got.filter((x) => x.method === "session/update").map((x) => x.params.update);
  assert.ok(kinds.some((x) => x.sessionUpdate === "tool_call" && x.status === "in_progress"));
  assert.ok(kinds.some((x) => x.sessionUpdate === "tool_call_update" && x.status === "completed"));
  ask(4, "session/prompt", { sessionId, prompt: [{ type: "text", text: "more" }] });
  await w.until((x) => x.params?.update?.content?.text?.startsWith("nev"));
  w.send({ jsonrpc: "2.0", method: "session/cancel", params: { sessionId } });
  assert.equal((await w.until((x) => x.id === 4)).result.stopReason, "cancelled");
  assert.equal(await w.end(), 0);
});

test("an editor that shows forms gets the whole form at once", async (t) => {
  const html = `<form><p>Pick.</p><input type="radio" name="db" value="pg"><input type="radio" name="db" value="lite"><input type="number" name="n" required></form>`;
  const l = await lab(t, [{ calls: [["ask", { html }]] }, { say: "done" }]);
  const w = wired(l, "--acp");
  const ask = (id, method, params) => w.send({ jsonrpc: "2.0", id, method, params });
  ask(1, "initialize", { protocolVersion: 1, clientCapabilities: { elicitation: { form: {} } } });
  await w.until((x) => x.id === 1);
  ask(2, "session/new", { cwd: l.src, mcpServers: [] });
  const { sessionId } = (await w.until((x) => x.id === 2)).result;
  ask(3, "session/prompt", { sessionId, prompt: [{ type: "text", text: "go" }] });
  const form = await w.until((x) => x.method === "elicitation/create");
  assert.equal(form.params.mode, "form");
  assert.deepEqual(form.params.requestedSchema.properties.db.enum, ["pg", "lite"]);
  assert.deepEqual(form.params.requestedSchema.required, ["n"]);
  w.send({
    jsonrpc: "2.0",
    id: form.id,
    result: { action: "accept", content: { db_other: "duck", n: 3 } },
  });
  await w.until((x) => x.id === 3);
  const said = l.asked[1].body.messages.at(-1).content;
  assert.deepEqual(JSON.parse(said.slice(said.indexOf("{"))), { db: "duck", n: 3 });
  assert.equal(await w.end(), 0);
});

test("an answer must fit the schema", async (t) => {
  const l = await lab(t, [
    { say: 'Here: {"n": "three"}' },
    { say: '```json\n{"n": 3}\n```' },
    ...Array(3).fill({ say: '{"n": 3, "x": 1}' }),
  ]);
  const schema = JSON.stringify({
    type: "object",
    required: ["n"],
    properties: { n: { type: "integer" } },
    additionalProperties: false,
  });
  const ask = async () => {
    const words = ["ask", "how many?", "--engine", "local", "--url", l.url, "--model", "m"];
    const child = spawn(BIN, [...words, "--schema", schema], { env: l.env, cwd: l.src });
    let out = "";
    for (const s of [child.stdout, child.stderr]) s.on("data", (x) => (out += x));
    const [code] = await once(child, "close");
    return { code, out };
  };
  assert.deepEqual(await ask(), { code: 0, out: '{"n":3}\n' });
  assert.match(JSON.stringify(l.asked[1].body), /n must be integer/);
  const bad = await ask();
  assert.equal(bad.code, 2);
  assert.match(bad.out, /not in the schema/);
});

test("GitHub is only looked at, and only with the web open", async (t) => {
  const calls = [
    ["github", { words: ["pr", "list"] }],
    ["github", { words: ["pr", "merge", "3"] }],
    ["github", { words: ["pr", "view", "3", "--web"] }],
  ];
  const l = await lab(t, [{ calls }, { say: "ok" }, { calls: [calls[0]] }, { say: "ok" }]);
  const gh = join(l.root, "gh");
  writeFileSync(gh, '#!/bin/sh\necho "gh $*"\n');
  chmodSync(gh, 0o755);
  l.env.GH_BIN = gh;
  await l.pipe("go\n", "--web");
  const [list, merge, web] = answers(l);
  assert.equal(list.trim(), "gh pr list");
  assert.match(merge, /only these are possible/);
  assert.match(web, /no browser/);
  await l.pipe("go\n");
  assert.match(answers(l)[0], /Failed/);
});

test("a picture is made by the server of the settings", async (t) => {
  const png = Buffer.from("\x89PNG made", "latin1");
  let asked;
  const server = createServer(async (req, res) => {
    asked = JSON.parse((await req.setEncoding("utf8").toArray()).join(""));
    res.end(JSON.stringify({ data: [{ b64_json: png.toString("base64") }] }));
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => server.close());
  const call = ["make_picture", { about: "a cat", path: "art/cat.png" }];
  const l = await lab(t, [{ calls: [call] }, { say: "ok" }]);
  config(l, { pictures: { url: `http://127.0.0.1:${server.address().port}/v1`, model: "paint" } });
  await l.pipe("go\n", "--web");
  assert.match(answers(l)[0], /made art\/cat\.png/);
  assert.equal(asked.model, "paint");
  assert.deepEqual(readFileSync(join(l.src, "art", "cat.png")), png);
});

test("a text is read aloud into a file", async (t) => {
  const l = await lab(t, [
    { calls: [["make_speech", { text: "hello there", path: "hi.m4a" }]] },
    { say: "ok" },
  ]);
  await l.pipe("go\n");
  assert.equal(answers(l)[0], "wrote hi.m4a");
  // An MP4 file says so in its first box.
  assert.equal(readFileSync(join(l.src, "hi.m4a")).toString("latin1", 4, 8), "ftyp");
});
