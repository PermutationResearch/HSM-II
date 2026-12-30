// One MCP server for all chats of a folder.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { existsSync, mkdirSync, readFileSync, readdirSync, statSync, writeFileSync } from "node:fs";
import { connect } from "node:net";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, lab } from "./chat-bench.mjs";

const SERVER = `import { createInterface } from "node:readline";
import { appendFileSync } from "node:fs";
const say = (x) => console.log(JSON.stringify({ jsonrpc: "2.0", ...x }));
const note = (x) => appendFileSync(process.env.NOTES, x + "\\n");
let count = 0;
note("start " + process.pid);
for await (const line of createInterface({ input: process.stdin })) {
  const { id, method, params } = JSON.parse(line);
  note(method + (method === "tools/call" ? " " + id : ""));
  if (id === undefined) continue;
  if (method === "initialize") say({ id, result: { protocolVersion: "2025-06-18", capabilities: {} } });
  if (method === "tools/list") say({ id, result: { tools: [{ name: "add" }, { name: "wait" }, { name: "die" }] } });
  if (method !== "tools/call") continue;
  if (params.name === "die") process.exit(1);
  const text = String((count += 1));
  setTimeout(() => say({ id, result: { content: [{ type: "text", text }] } }), params.name === "wait" ? 1500 : 0);
}
note("ended");
`;

async function shop(t, steps, more = {}) {
  const l = await lab(t, steps);
  const notes = join(l.root, "notes");
  writeFileSync(notes, "");
  writeFileSync(join(l.root, "server.mjs"), SERVER);
  mkdirSync(l.env.AGENT_CONFIG, { recursive: true });
  const server = {
    command: process.execPath,
    args: [join(l.root, "server.mjs")],
    env: { NOTES: notes, SECRET: "s-77" },
  };
  writeFileSync(
    join(l.env.AGENT_CONFIG, "mcp.json"),
    JSON.stringify({ mcpServers: { my: { ...server, ...more } } }),
  );
  const seen = () => readFileSync(notes, "utf8").trim().split("\n");
  const count = (what) => seen().filter((x) => x.startsWith(what)).length;
  /** A chat that stays open. */
  const open = () => {
    const child = spawn(BIN, ["chat", l.src, "--model", "m", "--url", l.url], { env: l.env });
    let out = "";
    for (const s of [child.stdout, child.stderr])
      s.setEncoding("utf8").on("data", (x) => (out += x));
    t.after(() => child.kill());
    return {
      child,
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
  const until = async (what) => {
    for (let k = 0; k < 400 && !what(); k++) await new Promise((r) => setTimeout(r, 25));
    assert.ok(what(), seen().join("\n"));
  };
  return { ...l, seen, count, open, until };
}

const calls = (...names) => names.map((n) => ({ calls: [[`my__${n}`, {}]] }));
const heardBy = (l) =>
  l.asked
    .flatMap((q) => q.body.messages.filter((m) => m.role === "tool").map((m) => m.content))
    .at(-1);

test("two chats use one server, which keeps its state and ends after the last", async (t) => {
  const l = await shop(t, [
    ...calls("add"),
    { say: "reply-1" },
    ...calls("add"),
    { say: "reply-2" },
    ...calls("add"),
    { say: "reply-3" },
  ]);
  const a = l.open();
  a.say("go");
  await a.heard(/reply-1/);
  assert.equal(heardBy(l), "1");
  const b = l.open();
  b.say("go");
  await b.heard(/reply-2/);
  assert.equal(heardBy(l), "2");
  await a.end();
  b.say("again");
  await b.heard(/reply-3/);
  assert.equal(heardBy(l), "3");
  assert.equal(l.count("start"), 1);
  assert.equal(l.count("initialize"), 1);
  assert.equal(l.count("notifications/initialized"), 1);
  await b.end();
  await l.until(() => l.count("ended") === 1);
  await l.until(() => readdirSync(join(l.root, "state/shared/mcp")).length === 0);
});

test("only the chats get in, and what the server is started with stays closed", async (t) => {
  const l = await shop(t, [
    ...calls("add"),
    {
      calls: [
        [
          "bash",
          { command: "cat ../state/chat-*/mcp.json; cat ../state/shared/mcp/*/*.json; echo end" },
        ],
      ],
    },
    { say: "reply-1" },
  ]);
  const a = l.open();
  a.say("go");
  await a.heard(/reply-1/);
  assert.doesNotMatch(heardBy(l), /s-77/);
  const folder = join(l.root, "state/shared/mcp");
  const at = join(folder, readdirSync(folder)[0], "at");
  assert.equal(statSync(join(at, "..")).mode & 0o77, 0);
  const s = connect(Number(readFileSync(at, "utf8").split(" ")[0]), "127.0.0.1");
  s.write(`no\n{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"add"}}\n`);
  await once(s, "close");
  assert.equal(l.count("tools/call"), 1);
  await a.end();
});

test("a server that ends is started again for the next turn, and a chat taken up again has it", async (t) => {
  const l = await shop(t, [
    ...calls("die"),
    { say: "reply-1" },
    ...calls("add"),
    { say: "reply-2" },
    ...calls("add"),
    { say: "reply-3" },
  ]);
  const a = l.open();
  a.say("go");
  await a.heard(/reply-1/);
  assert.match(heardBy(l), /MCP server my has stopped/);
  a.say("again");
  await a.heard(/reply-2/);
  assert.equal(heardBy(l), "1");
  await a.end();
  await l.until(
    () =>
      !existsSync(join(l.root, "state/shared/mcp")) ||
      !readdirSync(join(l.root, "state/shared/mcp")).length,
  );
  const r = await l.pipe("more\n", "--resume", l.state()[0]);
  assert.match(r.out, /reply-3/, r.err);
  assert.equal(l.count("start"), 3);
});

test("a server that cannot start says why, and one may keep its servers to itself", async (t) => {
  const bad = await shop(t, [{ say: "reply-1" }], { command: "/no/such/program" });
  const r = await bad.pipe("go\n");
  assert.match(r.out + r.err, /no.such.program/);
  const own = await shop(t, [...calls("add"), { say: "reply-1" }], { shared: false });
  await own.pipe("go\n");
  assert.equal(heardBy(own), "1");
  assert.ok(!existsSync(join(own.root, "state/shared/mcp")));
});
