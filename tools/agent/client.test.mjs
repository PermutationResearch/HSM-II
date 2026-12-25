// Programs that drive a chat: the client libraries and what they stand on.
import assert from "node:assert/strict";
import { execFile, spawn } from "node:child_process";
import { once } from "node:events";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { promisify } from "node:util";
import { BIN, lab } from "./chat-bench.mjs";
import { Agent } from "./client/agent_client.ts";

const PNG =
  "iVBORw0KGgoAAAANSUhEUgAAAAgAAAAICAIAAABLbSncAAAAEUlEQVR4nGP476CAFTEMLQkAgYZXwe7TlFMAAAAASUVORK5CYII=";

const open = (t, l, more = {}, args = []) =>
  Agent.start({
    program: BIN,
    dir: l.src,
    env: l.env,
    args: ["--model", "m", "--url", l.url, ...args],
    ...more,
  }).then((a) => {
    t.after(() => a.close());
    return a;
  });

test("a program asks, reads the state, and gives commands", async (t) => {
  const l = await lab(t, [{ say: "first" }, { say: "second" }]);
  const a = await open(t, l);
  const heard = [];
  a.on((e) => heard.push(e.type));
  const one = await a.prompt("one");
  assert.deepEqual([one.text, one.ok], ["first", true]);
  assert.ok(heard.includes("text"));
  const s = await a.get("state");
  assert.deepEqual([s.chat, s.model, s.plan, s.turns, s.loop], [a.chat, "m", false, 1, null]);
  assert.deepEqual(await a.get("talk"), [{ asked: "one", said: "first" }]);
  assert.equal((await a.get("messages")).at(-1).content, "first");
  assert.ok((await a.get("commands")).some((c) => c.name === "/model"));
  assert.ok((await a.get("tools")).some((c) => c.name === "bash"));
  assert.match(await a.command("/help"), /\/compact/);
  await a.command("/model other");
  assert.equal((await a.get("state")).model, "other");
  await a.prompt("two");
  assert.equal(l.asked[1].body.model, "other");
  await assert.rejects(a.command("/nothing-like-it"), /nothing-like-it/);
  await assert.rejects(a.get("nonsense"), /there is no nonsense/);
  const ran = await a.run("echo hi; exit 3");
  assert.deepEqual([ran.code, ran.text], [3, "hi\n"]);
  assert.equal(await a.close(), 0);
  await assert.rejects(a.prompt("late"), /closed/);
});

test("it lends tools, which run in the program", async (t) => {
  const l = await lab(t, [
    { calls: [["stock", { item: "tea" }]] },
    { calls: [["stock", { item: "gold" }]] },
    { say: "seven" },
    { calls: [["stock", { item: "tea" }]] },
    { say: "off" },
  ]);
  const got = [];
  const tools = {
    stock: {
      description: "How many are left",
      input: { type: "object", properties: { item: { type: "string" } } },
      run: async (x) => {
        got.push(x.item);
        if (x.item === "gold") throw new Error("no gold");
        return { left: 7 };
      },
    },
  };
  const a = await open(t, l, { tools });
  assert.equal((await a.prompt("how many?")).text, "seven");
  assert.deepEqual(got, ["tea", "gold"]);
  const offered = l.asked[0].body.tools.map((x) => x.function);
  assert.equal(offered.find((x) => x.name === "stock").description, "How many are left");
  const answers = l.asked[2].body.messages.filter((m) => m.role === "tool").map((m) => m.content);
  assert.equal(answers[0], '{"left":7}');
  assert.match(answers[1], /no gold/);
  await a.command("/plan");
  await a.prompt("and now?");
  assert.ok(!l.asked[3].body.tools.some((x) => x.function.name === "stock"));
  assert.equal(got.length, 2);
  await assert.rejects(a.lend({ bash: tools.stock }), /there is a tool bash already/);
});

test("it goes to another chat and back, with its tools", async (t) => {
  const l = await lab(t, [{ say: "first" }, { say: "second" }, { say: "third" }]);
  const a = await open(t, l, { tools: { mine: { description: "x", run: () => "y" } } });
  await a.prompt("one");
  const before = a.chat;
  await a.command("/fork");
  assert.notEqual(a.chat, before);
  await a.prompt("two");
  assert.ok(l.asked[1].body.tools.some((x) => x.function.name === "mine"));
  await a.command(`/resume ${before}`);
  assert.equal(a.chat, before);
  await a.command("/new");
  await a.prompt("three");
  assert.ok(!JSON.stringify(l.asked[2].body.messages).includes("first"));
});

test("questions, steering, stopping and pictures", async (t) => {
  const l = await lab(t, [
    { calls: [["bash", { command: "echo no > made" }]] },
    { calls: [["bash", { command: "echo yes > made" }]] },
    { say: "done" },
    { say: "never ending", hang: true, cut: true },
    { say: "seen" },
  ]);
  const asked = [];
  const question = (q) => (asked.push(q), /yes|sent-/.test(q.text) ? "y" : "n");
  const a = await open(t, l, { question }, ["--approve", "always"]);
  await a.prompt("go");
  assert.equal(readFileSync(join(l.src, "made"), "utf8"), "yes\n");
  assert.deepEqual([asked.length, asked[0].kind], [2, "allow"]);
  const off = a.on((e) => e.type === "text" && a.stop());
  const stopped = await a.prompt("more");
  assert.equal(stopped.ok, false);
  off();
  const notes = [];
  a.on((e) => e.type === "note" && notes.push(e.text));
  await a.prompt("look", { images: [{ type: "image/png", data: PNG }] });
  assert.match(
    l.asked.at(-1).body.messages.at(-1).content,
    /A picture: .*sent-.*\.png/,
    notes.join(),
  );
  const bad = await a.prompt("look", { images: [{ type: "text/html", data: PNG }] });
  assert.match(bad.why, /not text\/html/);
});

test("a loop goes on by itself, and what cannot start says why", async (t) => {
  const l = await lab(t, [{ say: "1st" }, { say: "2nd" }, { say: "3rd" }]);
  const a = await open(t, l);
  const seen = [];
  const over = new Promise((yes) =>
    a.on((e) => e.type === "done" && (seen.push(e.text), seen.length === 2 && yes())),
  );
  await a.command("/loop 2 again");
  await over;
  assert.equal(l.asked[1].body.messages.at(-1).content, "again");
  await assert.rejects(
    Agent.start({ program: BIN, dir: "/no/such/place", env: l.env }),
    /no\/such\/place/,
  );
  await assert.rejects(Agent.start({ program: "/no/such/agent" }), /ENOENT/);
});

test("the same from Python", async (t) => {
  const l = await lab(t, [
    { calls: [["stock", { item: "tea" }]] },
    { say: "seven" },
    { say: "never ending", hang: true, cut: true },
    { say: "fresh" },
  ]);
  const file = join(l.root, "drive.py");
  writeFileSync(
    file,
    `import json, sys, threading
sys.path.insert(0, sys.argv[1])
from agent_client import Agent, AgentError, Tool
_, _, program, dir, url = sys.argv
seen = []
def heard(e):
    seen.append(e["type"])
    if e["type"] == "text" and "nev" in e["text"]: a.stop()
tools = {"stock": Tool("How many are left", lambda x: {"left": len(x["item"])})}
with Agent(dir, program=program, args=["--model", "m", "--url", url], tools=tools, on_event=heard) as a:
    one = a.prompt("how many?")
    first = a.chat
    two = a.prompt("more")
    a.command("/fork")
    three = a.ask("again").result()
    try: a.get("nonsense")
    except AgentError as e: bad = str(e)
    out = [one.text, one.ok, two.ok, three.text, a.chat != first, a.get("state")["turns"], a.run("echo hi")["text"], "/compact" in a.command("/help"), bad]
try: Agent(program="/no/such/agent")
except AgentError as e: out.append("No such" in str(e))
try: a.prompt("late")
except AgentError as e: out.append(str(e))
print(json.dumps(out))
`,
  );
  const words = [file, join(import.meta.dirname, "client"), BIN, l.src, l.url];
  const child = spawn("python3", words, { env: l.env });
  let out = "",
    err = "";
  child.stdout.on("data", (x) => (out += x));
  child.stderr.on("data", (x) => (err += x));
  await once(child, "close");
  assert.equal(err, "");
  const got = JSON.parse(out);
  assert.match(got.splice(8, 1)[0], /there is no nonsense/);
  assert.deepEqual(got, [
    "seven",
    true,
    false,
    "fresh",
    true,
    3,
    "hi\n",
    true,
    true,
    "the chat is closed",
  ]);
  const tool = l.asked[1].body.messages.find((m) => m.role === "tool");
  assert.equal(tool.content, '{"left": 3}');
  assert.ok(existsSync(l.src));
});

test("extensions hear a program that drives the chat as they hear a person", async (t) => {
  const l = await lab(t, [{ say: "fine" }]);
  const log = join(l.root, "log");
  const file = join(l.root, "one.mjs");
  writeFileSync(
    file,
    `import { appendFileSync } from "node:fs";
export default (pi) => {
  const note = (w) => appendFileSync(${JSON.stringify(log)}, w + "\\n");
  pi.on("session_start", () => note("start"));
  pi.on("session_shutdown", () => note("end"));
  pi.on("input", (e) => e.text === "mine" ? { handled: true } : { text: e.text + " please" });
};`,
  );
  const r = await l.pipe('{"id":1,"say":"mine"}\n{"id":2,"say":"look"}\n', "--json", "-e", file);
  assert.equal(r.code, 0, r.err);
  assert.equal(l.asked.length, 1, "the first was dealt with by the extension");
  assert.match(l.asked[0].body.messages.at(-1).content, /look please/);
  assert.equal(readFileSync(log, "utf8"), "start\nend\n");
});

const NAMED = `
import json, sys
sys.path.insert(0, sys.argv[1])
from agent_client import Agent
with Agent(dir=sys.argv[3], program=sys.argv[2], args=["--model", "m", "--url", sys.argv[4]]) as a:
    first = a.chat
    a.set_model("other")
    a.set_session_name("from python")
    a.follow_up("hi")
    said = a.get_last_assistant_text()
    state = a.get_state()
    a.export_html(sys.argv[3] + "/py.html")
    a.new_session()
    a.switch_session(first)
    print(json.dumps([said, state["model"], state["title"], a.get_state()["chat"] == first, a.get_last_assistant_text()]))
    a.fork()
    assert a.get_state()["chat"] != first
    a.set_fast_mode(True)
    a.set_slow_mode(True)
    a.set_fast_mode(False)
    assert a.get_session_stats()
    assert a.bash("printf hi")["text"] == "hi"
`;

test("both libraries have omp's names for the session methods", async (t) => {
  const l = await lab(t, [{ say: "one" }, { say: "two" }]);
  const a = await open(t, l);
  const first = a.chat;
  await a.setModel("other");
  await a.setThinkingLevel("high");
  await a.setSessionName("from a program");
  await a.prompt("hello");
  assert.equal(await a.getLastAssistantText(), "one");
  const state = await a.getState();
  assert.deepEqual([state.model, state.think, state.title], ["other", "high", "from a program"]);
  assert.ok((await a.getAvailableCommands()).length > 0);
  assert.ok((await a.getAvailableModels()).includes("m"));
  await a.exportHtml(join(l.src, "ts.html"));
  assert.match(readFileSync(join(l.src, "ts.html"), "utf8"), /hello/u);
  await a.newSession();
  assert.equal(await a.getLastAssistantText(), null);
  await a.switchSession(first);
  assert.equal((await a.getState()).chat, first);
  await a.fork();
  assert.notEqual((await a.getState()).chat, first);
  await a.setFastMode(true);
  await a.setSlowMode(true);
  await a.setFastMode(false);
  assert.match(await a.getSessionStats(), /\S/u);
  assert.equal((await a.bash("printf hi")).text, "hi");

  const file = join(l.root, "named.py");
  writeFileSync(file, NAMED);
  const words = [file, join(import.meta.dirname, "client"), BIN, l.src, l.url];
  const child = spawn("python3", words, { env: l.env });
  let out = "",
    err = "";
  child.stdout.on("data", (x) => (out += x));
  child.stderr.on("data", (x) => (err += x));
  await once(child, "close");
  assert.equal(err, "");
  assert.deepEqual(JSON.parse(out), ["two", "other", "from python", true, null]);
  assert.match(readFileSync(join(l.src, "py.html"), "utf8"), /hi/u);
});

const RPC = `
import os, sys
sys.path.insert(0, sys.argv[1])
from agent_client import RpcClient
os.environ["PATH"] = sys.argv[2] + os.pathsep + os.environ["PATH"]
with RpcClient(provider="stand", model="m", cwd=sys.argv[3]) as client:
    state = client.get_state()
    turn = client.prompt_and_wait("Reply with just the word hello")
    print(state["model"], turn.require_assistant_text())
`;

test("the Python example of omp's rpc.md runs with the package's name changed", async (t) => {
  const l = await lab(t, [{ say: "hello" }]);
  mkdirSync(l.env.AGENT_CONFIG, { recursive: true });
  writeFileSync(
    join(l.env.AGENT_CONFIG, "config.json"),
    JSON.stringify({ providers: { stand: { url: l.url, key_env: "AGENT_API_KEY" } } }),
  );
  const file = join(l.root, "rpc.py");
  writeFileSync(file, RPC);
  const words = [file, join(import.meta.dirname, "client"), dirname(BIN), l.src];
  const { stdout } = await promisify(execFile)("python3", words, { env: l.env });
  assert.equal(stdout, "stand/m hello\n");
});
