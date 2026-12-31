// The `mcp.*` settings: a window for starting, a stop when unused, news of
// resources, an editor's servers, and many tools as one.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, lab } from "./chat-bench.mjs";

const SERVER = `import { createInterface } from "node:readline";
import { appendFileSync } from "node:fs";
const say = (x) => console.log(JSON.stringify({ jsonrpc: "2.0", ...x }));
const note = (x) => appendFileSync(process.env.NOTES, x + "\\n");
note("start " + (process.env.WHO ?? ""));
for await (const line of createInterface({ input: process.stdin })) {
  const { id, method, params } = JSON.parse(line);
  note(method + (params?.name ? " " + params.name + " " + JSON.stringify(params.arguments) : "") + (params?.uri ? " " + params.uri : ""));
  if (id === undefined) continue;
  const answer = (result) => say({ id, result });
  if (method === "initialize")
    setTimeout(() => answer({ protocolVersion: "2025-06-18", capabilities: { resources: { subscribe: true } } }), Number(process.env.DELAY ?? 0));
  else if (method === "tools/list") answer({ tools: ["add", "say"].map((name) => ({ name, description: "Does " + name })) });
  else if (method === "resources/list") answer({ resources: [{ uri: "note://one", name: "one" }] });
  else if (method === "tools/call") {
    answer({ content: [{ type: "text", text: "did " + params.name }] });
    if (params.name === "add") say({ method: "notifications/resources/updated", params: { uri: "note://one" } });
  } else answer({});
}
`;

/** A chat's lab with these MCP servers on disk, by name, and these settings. */
async function shop(t, steps, mcp = {}, servers = { my: {} }) {
  const l = await lab(t, steps);
  const notes = join(l.root, "notes");
  writeFileSync(notes, "");
  writeFileSync(join(l.root, "server.mjs"), SERVER);
  writeFileSync(
    join(l.root, "node_repl"),
    `#!/bin/sh\nexec ${process.execPath} ${l.root}/server.mjs\n`,
    { mode: 0o755 },
  );
  mkdirSync(l.env.AGENT_CONFIG, { recursive: true });
  const entry = ([name, { env, ...more }]) => [
    name,
    {
      command: process.execPath,
      args: [join(l.root, "server.mjs")],
      env: { NOTES: notes, WHO: name, ...env },
      ...more,
    },
  ];
  writeFileSync(
    join(l.env.AGENT_CONFIG, "mcp.json"),
    JSON.stringify({ mcpServers: Object.fromEntries(Object.entries(servers).map(entry)) }),
  );
  writeFileSync(join(l.env.AGENT_CONFIG, "config.json"), JSON.stringify({ mcp }));
  const seen = () => readFileSync(notes, "utf8").trim().split("\n");
  const count = (what) => seen().filter((x) => x.startsWith(what)).length;
  const open = () => {
    const child = spawn(BIN, ["chat", l.src, "--model", "m", "--url", l.url], { env: l.env });
    let out = "";
    for (const s of [child.stdout, child.stderr])
      s.setEncoding("utf8").on("data", (x) => (out += x));
    t.after(() => child.kill());
    return {
      say: (x) => child.stdin.write(`${x}\n`),
      heard: async (what) => {
        for (let k = 0; k < 400 && !what.test(out); k++)
          await new Promise((r) => setTimeout(r, 25));
        assert.match(out, what);
      },
      end: async () => {
        child.stdin.end();
        if (child.exitCode === null) await once(child, "exit");
      },
    };
  };
  const tools = (k) => l.asked[k].body.tools.map((x) => x.function.name);
  return { ...l, seen, count, open, tools, notes };
}

const call = (name, args = {}) => ({ calls: [[name, args]] });

test("a server past mcp.startupTimeoutMs is left out, and there the next time", async (t) => {
  const l = await shop(
    t,
    [{ say: "ALPHA" }, { say: "BRAVO" }],
    { startupTimeoutMs: 300 },
    { slow: { env: { DELAY: "1500" } } },
  );
  const chat = l.open();
  chat.say("first");
  await chat.heard(/ALPHA/);
  assert.ok(!l.tools(0).includes("slow__add"));
  await new Promise((r) => setTimeout(r, 6000));
  chat.say("second");
  await chat.heard(/BRAVO/);
  assert.ok(l.tools(1).includes("slow__add"), l.tools(1).join());
  await chat.end();
});

test("mcp.idleStopMinutes stops a shared server, and the next turn starts it", async (t) => {
  const l = await shop(t, [{ say: "ALPHA" }, { say: "BRAVO" }], { idleStopMinutes: 0.02 });
  const chat = l.open();
  chat.say("first");
  await chat.heard(/ALPHA/);
  await new Promise((r) => setTimeout(r, 7500));
  chat.say("second");
  await chat.heard(/BRAVO/);
  assert.equal(l.count("start"), 2);
  await chat.end();
});

test("a server our tools replace is skipped, unless mcp.builtinTransforms is off", async (t) => {
  for (const [mcp, there] of [
    [{}, false],
    [{ builtinTransforms: false }, true],
  ]) {
    const l = await shop(t, [{ say: "ok" }], mcp);
    writeFileSync(
      join(l.env.AGENT_CONFIG, "mcp.json"),
      JSON.stringify({
        mcpServers: { repl: { command: join(l.root, "node_repl"), env: { NOTES: l.notes } } },
      }),
    );
    await l.pipe("go\n");
    assert.equal(l.tools(0).includes("repl__add"), there);
  }
});

test("past mcp.namespaceThreshold a server's tools are one, and run as themselves", async (t) => {
  const l = await shop(
    t,
    [call("my__tools", { tool: "say", arguments: { x: 7 } }), { say: "ok" }],
    { namespaceThreshold: 1 },
  );
  await l.pipe("go\n");
  assert.ok(l.tools(0).includes("my__tools"));
  assert.ok(!l.tools(0).includes("my__say"));
  assert.ok(l.seen().includes('tools/call say {"x":7}'), l.seen().join("\n"));
});

test("mcp.notifications tells the model which resources changed", async (t) => {
  const l = await shop(t, [call("my__add"), { say: "ALPHA" }, { say: "BRAVO" }], {
    notifications: true,
  });
  const chat = l.open();
  chat.say("first");
  await chat.heard(/ALPHA/);
  chat.say("second");
  await chat.heard(/BRAVO/);
  assert.ok(l.seen().includes("resources/subscribe note://one"));
  assert.match(
    JSON.stringify(l.asked[2].body.messages),
    /resources that changed[^"]*my: note:\/\/one/,
  );
  await chat.end();
});

test("an editor's session takes its servers, and from disk only mcp.acpServers", async (t) => {
  for (const [named, disk] of [
    [[], false],
    [["my"], true],
  ]) {
    const l = await shop(t, [{ say: "ok" }], { acpServers: named });
    const child = spawn(BIN, ["chat", l.src, "--model", "m", "--url", l.url, "--acp"], {
      env: l.env,
    });
    t.after(() => child.kill());
    let out = "";
    child.stdout.setEncoding("utf8").on("data", (x) => (out += x));
    const send = (id, method, params) =>
      child.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", id, method, params })}\n`);
    const answered = async (id) => {
      for (let k = 0; k < 600; k++) {
        const line = out.split("\n").find((x) => x.includes(`"id":${id},`));
        if (line) return JSON.parse(line);
        await new Promise((r) => setTimeout(r, 25));
      }
      assert.fail(out);
    };
    send(1, "initialize", { protocolVersion: 1, clientCapabilities: {} });
    await answered(1);
    const theirs = {
      name: "ed",
      command: process.execPath,
      args: [join(l.root, "server.mjs")],
      env: [{ name: "NOTES", value: l.notes }],
    };
    send(2, "session/new", { cwd: l.src, mcpServers: [theirs] });
    const session = (await answered(2)).result.sessionId;
    send(3, "session/prompt", { sessionId: session, prompt: [{ type: "text", text: "go" }] });
    await answered(3);
    assert.ok(l.tools(0).includes("ed__add"), l.tools(0).join());
    assert.equal(l.tools(0).includes("my__add"), disk);
    child.stdin.end();
  }
});

test("mcp.evalNamespaces: a server is a name in eval cells, and only there", async (t) => {
  const l = await shop(
    t,
    [
      call("eval", { language: "py", code: "print(await my.say(x=7))" }),
      call("eval", { language: "js", code: "await my.add({ x: 1 })" }),
      { say: "ok" },
    ],
    { evalNamespaces: true },
  );
  await l.pipe("go\n");
  assert.ok(!l.tools(0).includes("my__say"));
  const about = l.asked[0].body.tools.find((x) => x.function.name === "eval").function.description;
  assert.match(about, /my\.say: Does say/);
  const said = (k) => l.asked[k].body.messages.at(-1).content;
  assert.match(said(1), /did say/);
  assert.match(said(2), /did add/);
  assert.equal(l.count('tools/call say {"x":7}'), 1);
});

test("mcp.renderMarkdownResults shows what a server's tool said as Markdown", async (t) => {
  for (const [renderMarkdownResults, marked] of [
    [true, true],
    [false, false],
  ]) {
    const l = await shop(t, [call("my__say", {}), { say: "ok" }], { renderMarkdownResults });
    writeFileSync(
      join(l.root, "server.mjs"),
      SERVER.replace('text: "did " + params.name', 'text: "Some **bold** words."'),
    );
    const { out } = await l.pipe("go\n");
    assert.equal(out.includes("Some bold words."), marked, out);
  }
});

test("mcp.notificationDebounceMs: what changes close together is told at once", async (t) => {
  for (const [notificationDebounceMs, both] of [
    [3000, true],
    [0, false],
  ]) {
    const l = await shop(t, [call("my__add", {}), { say: "ALPHA" }, { say: "BRAVO" }], {
      notifications: true,
      notificationDebounceMs,
    });
    writeFileSync(
      join(l.root, "server.mjs"),
      SERVER.replace(
        'if (params.name === "add") ',
        'if (params.name === "add") setTimeout(() => say({ method: "notifications/resources/updated", params: { uri: "note://two" } }), 1500);\n    if (params.name === "add") ',
      ),
    );
    const chat = l.open();
    chat.say("first");
    await chat.heard(/ALPHA/);
    chat.say("second");
    await chat.heard(/BRAVO/);
    const told = JSON.stringify(l.asked[2].body.messages);
    assert.match(told, /note:\/\/one/);
    assert.equal(told.includes("note://two"), both, told);
    await chat.end();
  }
});

test("mcp.shared: chats of a folder use one server, unless it is off", async (t) => {
  for (const [shared, started] of [
    [true, 1],
    [false, 2],
  ]) {
    const l = await shop(t, [{ say: "ALPHA" }, { say: "BRAVO" }], { shared });
    const one = l.open();
    one.say("first");
    await one.heard(/ALPHA/);
    const two = l.open();
    two.say("second");
    await two.heard(/BRAVO/);
    assert.equal(l.count("start"), started);
    await one.end();
    await two.end();
  }
});

/** A server with two families of three tools, and one on its own. */
const MANY = SERVER.replace(
  'tools: ["add", "say"]',
  'tools: ["auth_get", "auth_put", "auth_who", "cloud_up", "cloud_down", "cloud_ls", "ping"]',
);

test("a namespace splits into groups in eval cells", async (t) => {
  const l = await shop(
    t,
    [
      call("eval", {
        language: "py",
        code: "print(await my.auth.get(x=1)); print(await my.ping())",
      }),
      call("eval", { language: "js", code: "await my.cloud.ls({ x: 2 })" }),
      { say: "ok" },
    ],
    { namespaceThreshold: 1 },
  );
  writeFileSync(join(l.root, "server.mjs"), MANY);
  await l.pipe("go\n");
  assert.equal(l.count('tools/call auth_get {"x":1}'), 1, JSON.stringify(l.asked[1].body.messages));
  assert.equal(l.count("tools/call ping"), 1);
  assert.equal(l.count('tools/call cloud_ls {"x":2}'), 1);
});

test("with tools.commands, a namespace is the bash command mcp-NAME", async (t) => {
  const command =
    "mcp-my --help; mcp-my cloud --help; mcp-my auth get --x 3; mcp-my cloud_up --x 4";
  const l = await shop(t, [call("bash", { command }), { say: "ok" }], { namespaceThreshold: 1 });
  writeFileSync(join(l.root, "server.mjs"), MANY);
  writeFileSync(
    join(l.env.AGENT_CONFIG, "config.json"),
    JSON.stringify({ mcp: { namespaceThreshold: 1 }, tools: { commands: true } }),
  );
  await l.pipe("go\n");
  assert.ok(!l.tools(0).includes("my__tools"), l.tools(0).join());
  const said = l.asked[1].body.messages.at(-1).content;
  assert.match(said, /mcp-my auth get/);
  assert.match(said, /mcp-my cloud down/);
  assert.equal(l.count('tools/call auth_get {"x":3}'), 1, said);
  assert.equal(l.count('tools/call cloud_up {"x":4}'), 1, said);
});

test("the local knowledge link stays out of MCP and model requests", async (t) => {
  for (const shared of [false, true]) {
    const l = await shop(t, [{ say: "LOCAL_DONE" }], { shared });
    const token = "0a".repeat(16);
    l.env.BLOOD_KNOWLEDGE_URL = "http://127.0.0.1:9/" + token + "/";
    writeFileSync(
      join(l.root, "server.mjs"),
      SERVER.replace(
        'note("start "',
        'if (process.env.BLOOD_KNOWLEDGE_URL) note("unexpected link"); note("start "',
      ),
    );
    const helper = join(l.root, "fixture-reader");
    writeFileSync(helper, "#!/bin/sh\necho LOCAL_KNOWLEDGE_ONLY\n", { mode: 0o700 });
    l.env.BLOOD_KNOWLEDGE_BIN = helper;
    const chat = l.open();
    chat.say("/knowledge /guide/recovery");
    await chat.heard(/LOCAL_KNOWLEDGE_ONLY/);
    assert.equal(l.asked.length, 0);
    chat.say("Check this local reference " + l.env.BLOOD_KNOWLEDGE_URL);
    await chat.heard(/LOCAL_DONE/);
    await chat.end();
    assert.equal(l.count("start"), 1);
    assert.equal(l.count("unexpected link"), 0);
    assert.equal(l.asked.length, 1);
    const request = JSON.stringify(l.asked[0].body);
    assert.match(request, /Check this local reference/);
    assert.doesNotMatch(request, /LOCAL_KNOWLEDGE_ONLY|\/guide\/recovery/);
    assert.ok(!request.includes(token));
  }
});
