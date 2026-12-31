// `--engine acp:…`: another company's agent program over the Agent Client
// Protocol, against a stand-in one.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { BIN } from "./shop-bench.mjs";

const AGENT = `
import { appendFileSync, writeFileSync } from "node:fs";
import { createInterface } from "node:readline";
const out = (m) => process.stdout.write(JSON.stringify({ jsonrpc: "2.0", ...m }) + "\\n");
const say = (text) =>
  out({ method: "session/update", params: { sessionId: "s1", update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text } } } });
let open;
for await (const line of createInterface({ input: process.stdin })) {
  const m = JSON.parse(line);
  // Where it may only look, the folder cannot be written to.
  try { appendFileSync("got.jsonl", line + "\\n"); } catch {}
  if (m.method === "session/new" && process.argv[2] === "locked") out({ id: m.id, error: { code: -32000, message: "Authentication required" } });
  else if (m.method === "initialize") out({ id: m.id, result: { protocolVersion: 1, agentCapabilities: { loadSession: false } } });
  else if (m.method === "session/new") out({ id: m.id, result: { sessionId: "s1" } });
  else if (m.method === "session/prompt") {
    const text = m.params.prompt[0].text;
    open = m.id;
    if (text.endsWith("crash")) { say("half"); process.stdout.write("boom: out of memory\\n"); process.exit(3); }
    if (text.endsWith("slow")) { say("working"); continue; }
    if (text.endsWith("risky")) {
      out({ id: "p1", method: "session/request_permission", params: { sessionId: "s1", toolCall: { toolCallId: "t1", title: "Run rm -rf build", rawInput: { command: "rm -rf build" } }, options: [{ optionId: "yes", name: "Yes", kind: "allow_once" }, { optionId: "no", name: "No", kind: "reject_once" }] } });
      continue;
    }
    if (text.endsWith("escape")) {
      let done = "written";
      try { writeFileSync("../outside.txt", "x"); } catch { done = "refused"; }
      say("outside " + done + ", key " + (process.env.STAND_KEY ?? "none") + ", other " + (process.env.OTHER_KEY ?? "none"));
    } else if (text.includes("Write down what is needed")) say("SUMMARY-9" + (text.includes("first words") ? " of all" : ""));
    else if (text.includes("Which facts from it")) say("- The door is blue.");
    else if (text.includes("A question beside the work")) say("BESIDE-7" + (text.includes("first words") ? " knowing" : ""));
    else say("hello from outside");
    out({ id: m.id, result: { stopReason: "end_turn" } });
  } else if (m.method === "session/cancel") {
    writeFileSync("cancelled", "yes");
    out({ id: open, result: { stopReason: "cancelled" } });
  } else if (m.id === "p1") {
    say("chose " + JSON.stringify(m.result.outcome));
    out({ id: open, result: { stopReason: "end_turn" } });
  }
}
`;

function lab(t, settings = {}) {
  const root = realpathSync(mkdtempSync(join(homedir(), ".agent-outer-")));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const work = join(root, "work");
  mkdirSync(work);
  mkdirSync(join(root, "config"));
  writeFileSync(join(root, "config/config.json"), JSON.stringify(settings));
  writeFileSync(join(work, "fake.mjs"), AGENT);
  const env = {
    PATH: process.env.PATH,
    HOME: homedir(),
    CHECKOUT_BIN: process.env.CHECKOUT_BIN ?? join(import.meta.dirname, "../checkout/checkout"),
    AGENT_KEYCHAIN: process.env.AGENT_KEYCHAIN,
    AGENT_CONFIG: join(root, "config"),
    AGENT_STATE: join(root, "state"),
    STAND_KEY: "given",
    OTHER_KEY: "kept-back",
  };
  const chat = (words = ["--network", "all"], engine = "acp:node fake.mjs") => {
    const child = spawn(BIN, ["chat", work, "--engine", engine, "--json", ...words], { env });
    t.after(() => child.kill("SIGKILL"));
    const events = [];
    let text = "";
    let rest = "";
    child.stdout.on("data", (d) => {
      rest += d;
      text += d;
      const lines = rest.split("\n");
      rest = lines.pop();
      for (const l of lines) if (l.startsWith("{")) events.push(JSON.parse(l));
    });
    child.stderr.on("data", (d) => (text += d));
    const send = (m) => child.stdin.write(JSON.stringify(m) + "\n");
    const until = async (want) => {
      const end = Date.now() + 20_000;
      while (!want()) {
        assert.ok(Date.now() < end, `nothing came:\n${text}`);
        await new Promise((r) => setTimeout(r, 30));
      }
    };
    const end = async () => {
      child.stdin.end();
      await once(child, "close");
      return text;
    };
    return { child, events, send, until, end, all: () => text };
  };
  const got = () =>
    readFileSync(join(work, "got.jsonl"), "utf8")
      .trim()
      .split("\n")
      .map((l) => JSON.parse(l));
  return { root, work, env, chat, got };
}

test("its words are shown, and it gets the folder and nothing of ours", async (t) => {
  const l = lab(t);
  const c = l.chat();
  c.send({ say: "hi" });
  await c.until(() => c.all().includes("hello from outside"));
  const text = await c.end();
  assert.match(text, /hello from outside/);
  const [first, second] = l.got();
  assert.equal(first.params.clientCapabilities.terminal, false);
  assert.deepEqual(second.params, { cwd: l.work, mcpServers: [] });
});

test("what it asks leave for is asked of the person, and no stays no", async (t) => {
  const l = lab(t);
  const c = l.chat();
  c.send({ say: "do something risky" });
  await c.until(() => c.events.some((e) => e.type === "question"));
  const q = c.events.find((e) => e.type === "question");
  assert.match(q.text, /Run rm -rf build[^]*"command":"rm -rf build"/);
  c.send({ id: q.id, answer: "n" });
  await c.until(() => c.all().includes("chose"));
  await c.end();
  assert.deepEqual(l.got().at(-1).result.outcome, { outcome: "selected", optionId: "no" });
});

test("it is caged: nothing outside the folder, only the variables named", async (t) => {
  const l = lab(t, { acp: { env: ["STAND_KEY"] } });
  const c = l.chat();
  c.send({ say: "escape" });
  await c.until(() => c.all().includes("outside "));
  await c.end();
  assert.match(c.all(), /outside refused, key given, other none/);
  assert.ok(!existsSync(join(l.root, "outside.txt")));
});

test("a stop is passed on to it", async (t) => {
  const l = lab(t);
  const c = l.chat();
  c.send({ say: "be slow" });
  await c.until(() => c.all().includes("working"));
  c.send({ stop: true });
  await c.until(() => existsSync(join(l.work, "cancelled")));
  c.send({ say: "hi" });
  await c.until(() => c.all().includes("hello from outside"));
  await c.end();
});

test("a crash in the middle is said, with its last words", async (t) => {
  const l = lab(t);
  const c = l.chat();
  c.send({ say: "crash" });
  await c.until(() => c.all().includes("ended without an answer"));
  await c.end();
  assert.match(c.all(), /half[^]*node ended without an answer: boom: out of memory/);
});

test("without the network it does not start, and an unknown one is named", async (t) => {
  const l = lab(t);
  const shut = l.chat([]);
  shut.send({ say: "hi" });
  await shut.until(() => shut.all().includes("--network all"));
  await shut.end();
  const none = l.chat(["--network", "all"], "acp:no-such-program-here");
  none.send({ say: "hi" });
  await none.until(() => none.all().includes("is not installed"));
  await none.end();
});

test("one that cannot sign in is said so, with what to do", async (t) => {
  const l = lab(t);
  const c = l.chat(["--network", "all"], "acp:node fake.mjs locked");
  c.send({ say: "hi" });
  await c.until(() => c.all().includes("could not sign in"));
  await c.end();
  assert.match(c.all(), /Sign in with its own command first[^]*cannot read the keychain/);
});

test("ask takes another's program too, and prints only its answer", async (t) => {
  const l = lab(t);
  const ask = (...words) =>
    spawnSync(BIN, ["ask", "hi", "--dir", l.work, "--engine", "acp:node fake.mjs", ...words], {
      env: l.env,
      encoding: "utf8",
    });
  const answered = ask("--network", "all");
  assert.equal(answered.status, 0, answered.stderr);
  assert.equal(answered.stdout, "hello from outside\n");
  assert.ok(!existsSync(join(l.work, "got.jsonl")), "it may only look");
  const shut = ask();
  assert.notEqual(shut.status, 0);
  assert.match(shut.stderr, /--network all/);
});

test("ask --schema and run take another maker's program", (t) => {
  const l = lab(t);
  writeFileSync(
    join(l.work, "maker.mjs"),
    `
import { writeFileSync } from "node:fs";
import { createInterface } from "node:readline";
const out = (m) => process.stdout.write(JSON.stringify({ jsonrpc: "2.0", ...m }) + "\\n");
const say = (text) =>
  out({ method: "session/update", params: { sessionId: "s1", update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text } } } });
let open;
for await (const line of createInterface({ input: process.stdin })) {
  const m = JSON.parse(line);
  if (m.method === "initialize") out({ id: m.id, result: { protocolVersion: 1, agentCapabilities: { loadSession: false } } });
  else if (m.method === "session/new") out({ id: m.id, result: { sessionId: "s1" } });
  else if (m.method === "session/prompt") {
    open = m.id;
    if (m.params.prompt[0].text.includes("fits this schema")) {
      say('{"n": 3}');
      out({ id: open, result: { stopReason: "end_turn" } });
    } else out({ id: "p1", method: "session/request_permission", params: { sessionId: "s1", toolCall: { title: "write done", kind: "edit", locations: [{ path: process.cwd() + "/done" }] }, options: [{ optionId: "yes", kind: "allow_once" }, { optionId: "no", kind: "reject_once" }] } });
  } else if (m.id === "p1") {
    if (m.result.outcome.optionId === "yes") writeFileSync("done", "yes\\n");
    say("written");
    out({ id: open, result: { stopReason: "end_turn" } });
  }
}
`,
  );
  const words = ["--engine", "acp:node maker.mjs", "--network", "all"];
  const run = (args) =>
    spawnSync(BIN, args, { cwd: l.work, env: l.env, encoding: "utf8", timeout: 120_000 });
  const schema = '{"type":"object","required":["n"],"properties":{"n":{"type":"number"}}}';
  const asked = run(["ask", "how many", "--schema", schema, ...words]);
  assert.equal(asked.status, 0, asked.stderr);
  assert.deepEqual(JSON.parse(asked.stdout), { n: 3 });
  const git = (...args) => spawnSync("git", args, { cwd: l.work, env: l.env });
  git("init", "-q");
  git("add", ".");
  git("commit", "-qm", "one");
  const ran = run(["run", "write done", "--check", "test -f done", "--dir", l.work, ...words]);
  assert.equal(ran.status, 0, ran.stderr);
  assert.match(ran.stdout, /\+yes/);
});

test("in a run it is given leave inside the copy, and none beyond it or without a cage", (t) => {
  const l = lab(t);
  writeFileSync(
    join(l.work, "maker.mjs"),
    `
import { writeFileSync } from "node:fs";
import { createInterface } from "node:readline";
const out = (m) => process.stdout.write(JSON.stringify({ jsonrpc: "2.0", ...m }) + "\\n");
const here = process.cwd();
const asks = [
  ["inside", { kind: "edit", locations: [{ path: here + "/done" }] }],
  ["outside", { kind: "edit", locations: [{ path: here + "/../elsewhere" }] }],
  ["linked", { kind: "read", rawInput: { path: "way-out/passwd" } }],
  ["fetched", { kind: "fetch", rawInput: { url: "https://example.com" } }],
  ["unnamed", { kind: "edit" }],
  ["command", { kind: "execute", rawInput: { command: "echo hi" } }],
];
const given = [];
let open;
let k = 0;
const next = () => {
  if (k < asks.length) out({ id: "p" + k, method: "session/request_permission", params: { sessionId: "s1", toolCall: { title: asks[k][0], ...asks[k][1] }, options: [{ optionId: "yes", kind: "allow_once" }, { optionId: "no", kind: "reject_once" }] } });
  else {
    writeFileSync("done", "given:" + given.join(",") + "\\n");
    out({ id: open, result: { stopReason: "end_turn" } });
  }
};
for await (const line of createInterface({ input: process.stdin })) {
  const m = JSON.parse(line);
  if (m.method === "initialize") out({ id: m.id, result: { protocolVersion: 1, agentCapabilities: { loadSession: false } } });
  else if (m.method === "session/new") out({ id: m.id, result: { sessionId: "s1" } });
  else if (m.method === "session/prompt") {
    open = m.id;
    next();
  } else if (m.id === "p" + k) {
    if (m.result.outcome.optionId === "yes") given.push(asks[k][0]);
    k += 1;
    next();
  }
}
`,
  );
  const git = (...args) => spawnSync("git", args, { cwd: l.work, env: l.env });
  symlinkSync("/etc", join(l.work, "way-out"));
  git("init", "-q");
  git("add", ".");
  git("commit", "-qm", "one");
  const run = (more, env = {}) =>
    spawnSync(
      BIN,
      ["run", "go", "--check", "test -f done", "--dir", l.work, "--engine", "acp:node maker.mjs"]
        .concat(["--network", "all"])
        .concat(more),
      { cwd: l.work, env: { ...l.env, ...env }, encoding: "utf8", timeout: 120_000 },
    );
  const given = (r) => {
    assert.equal(r.status, 0, r.stderr);
    const found = /^\+given:(.*)$/m.exec(r.stdout);
    assert.ok(found, r.stdout);
    return found[1];
  };
  assert.equal(given(run([])), "inside,command");
  assert.equal(given(run([], { AGENT_CAGE_BROKEN: "1" })), "");
  assert.equal(given(run(["--approve", "changes"])), "");
  const ours = spawnSync(
    BIN,
    ["run", "go", "--check", "true", "--dir", l.work, "--approve=always"],
    { env: l.env, encoding: "utf8" },
  );
  assert.notEqual(ours.status, 0);
  assert.match(ours.stderr, /holds only another maker's program/);
});

const prompts = (l) =>
  l
    .got()
    .filter((m) => m.method === "session/prompt")
    .map((m) => m.params.prompt[0].text);
const hellos = (c) => c.all().split("hello from outside").length - 1;

test("/compact, /btw and /learn work with it, and the summary stays in every question", async (t) => {
  const l = lab(t);
  const c = l.chat();
  c.send({ say: "first words" });
  await c.until(() => hellos(c) > 0);
  c.send({ say: "/btw what is it?" });
  await c.until(() => c.all().includes("BESIDE-7 knowing"));
  c.send({ say: "/learn" });
  await c.until(() => c.all().includes("The door is blue."));
  c.send({ say: "/compact" });
  await c.until(() => c.all().includes("summed up"));
  const before = hellos(c);
  c.send({ say: "second words" });
  await c.until(() => hellos(c) > before);
  const between = hellos(c);
  c.send({ say: "third words" });
  await c.until(() => hellos(c) > between);
  await c.end();
  const [second, third] = prompts(l).slice(-2);
  // It keeps no talk between two questions, so each brings the summary, once.
  for (const p of [second, third]) {
    assert.equal(p.split("SUMMARY-9 of all").length, 2, p);
    assert.doesNotMatch(p, /first words/);
  }
  assert.match(third, /second words[^]*third words$/);
});

test("/handoff starts a chat with it that keeps knowing the summary", async (t) => {
  const l = lab(t);
  const c = l.chat();
  c.send({ say: "first words" });
  await c.until(() => hellos(c) > 0);
  c.send({ say: "/handoff" });
  await c.until(() => c.all().includes("SUMMARY-9 of all"));
  for (const words of ["second words", "third words"]) {
    const n = hellos(c);
    c.send({ say: words });
    await c.until(() => hellos(c) > n);
  }
  await c.end();
  for (const p of prompts(l).slice(-2)) assert.equal(p.split("SUMMARY-9 of all").length, 2, p);
});
