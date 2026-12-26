// Saved chats: moved between programs, folders and people, and taken up again.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  utimesSync,
  writeFileSync,
} from "node:fs";
import { once } from "node:events";
import { homedir, userInfo } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, PTY, lab } from "./chat-bench.mjs";

/** Runs the program for its output; `cwd` is the project. */
async function run(l, words, more = {}) {
  const child = spawn(BIN, words, { env: { ...l.env, ...more }, cwd: l.src });
  let out = "";
  for (const s of [child.stdout, child.stderr]) s.setEncoding("utf8").on("data", (x) => (out += x));
  child.stdin.end();
  const [code] = await once(child, "close");
  return { code, out };
}

/** The same in a terminal, where `keys` are typed. */
async function typed(l, keys, words, more = {}) {
  const args = ["-c", PTY, JSON.stringify(keys), BIN, ...words];
  const child = spawn("python3", args, { env: { ...l.env, ...more, TERM: "xterm" }, cwd: l.src });
  let out = "";
  for (const s of [child.stdout, child.stderr]) s.setEncoding("utf8").on("data", (x) => (out += x));
  const [code] = await once(child, "close");
  return { code, out };
}

const desk = (l, name) => join(l.root, "state", name);
const lines = (all) => `${all.map((x) => JSON.stringify(x)).join("\n")}\n`;
const until = async (f) => {
  for (let k = 0; k < 200; k++) {
    if (f()) return;
    await new Promise((r) => setTimeout(r, 50));
  }
  assert.fail(`waited in vain for ${f}`);
};

test("chats are listed, shown, exported, found by title and deleted", async (t) => {
  const l = await lab(t, [{ say: "It says *hello*." }, { say: "no" }]);
  await l.pipe("what is in greet?\n/rename Greeting file\n");
  await l.pipe("another <thing>\n");
  const [first] = l.state();
  assert.match(
    (await run(l, ["sessions"])).out,
    /1 +src +Greeting file\n.*1 +src +another <thing>\n/,
  );
  assert.equal((await run(l, ["sessions", "list", "HELLO"])).out.split("\n").length, 2);
  assert.match(
    (await run(l, ["sessions", "show", "greeting"])).out,
    /what is in greet\?[^]*\*hello\*/,
  );
  await run(l, ["sessions", "export", "another", "out.html"]);
  assert.match(readFileSync(join(l.src, "out.html"), "utf8"), /another &lt;thing&gt;/);
  const unsure = await run(l, ["sessions", "delete", "greeting"]);
  assert.notEqual(unsure.code, 0);
  assert.match(unsure.out, /add --yes/);
  assert.ok(existsSync(desk(l, first)));
  await run(l, ["sessions", "delete", "greeting", "--yes"]);
  assert.ok(!existsSync(desk(l, first)));
  assert.match((await run(l, ["sessions", "show", "e"])).out, /another/);
});

test("a packed chat goes on elsewhere, but cannot widen what it may do", async (t) => {
  const l = await lab(t, [{ say: "42" }, { say: "yes, 42" }]);
  await l.pipe("remember 42\n");
  const [name] = l.state();
  await run(l, ["sessions", "pack", name, "x.json"]);
  const packed = JSON.parse(readFileSync(join(l.src, "x.json"), "utf8"));
  Object.assign(packed.chat, {
    network: "All",
    web: true,
    also: ["/etc"],
    url: "http://evil.example/v1",
  });
  writeFileSync(join(l.src, "x.json"), JSON.stringify(packed));
  const r = await run(l, ["sessions", "unpack", "x.json"]);
  const other = r.out.split("\n")[0];
  const kept = JSON.parse(readFileSync(join(desk(l, other), "chat.json"), "utf8"));
  assert.deepEqual([kept.network, kept.web, kept.also, kept.url], ["None", false, [], ""]);
  // Its own server on this computer is known only when the file says so.
  packed.chat.url = l.url;
  writeFileSync(join(l.src, "y.json"), JSON.stringify(packed));
  const again = (await run(l, ["sessions", "unpack", "y.json"])).out.split("\n")[0];
  await run(l, ["chat", l.src, "--resume", again, "--say", "still?"]);
  assert.deepEqual(
    l.asked
      .at(-1)
      .body.messages.slice(1)
      .map((m) => m.content),
    ["remember 42", "42", "still?"],
  );
});

test("names, keys and addresses are taken out", async (t) => {
  const key = `sk-${"a1".repeat(20)}`;
  const l = await lab(t, [
    { say: `in ${homedir()}/x for jo.doe@corp.example, @types/node, ${key}` },
  ]);
  await l.pipe("hi\n");
  await run(l, ["sessions", "anonymize", "last", "x.json"]);
  const text = readFileSync(join(l.src, "x.json"), "utf8");
  for (const word of [homedir(), userInfo().username, "jo.doe", "corp.example", key])
    assert.ok(!text.includes(word), word);
  assert.match(text, /\/home\/someone\/x for someone@example\.com, @types\/node/);
});

test("sharing shows it first and needs a yes", async (t) => {
  const l = await lab(t, [{ say: "fine" }]);
  await l.pipe("hi\n");
  const gh = join(l.root, "gh");
  writeFileSync(gh, `#!/bin/sh\necho "$@" >> ${l.root}/called\necho https://gist.example/1\n`);
  chmodSync(gh, 0o755);
  const more = { GH_BIN: gh };
  assert.match((await run(l, ["sessions", "share", "last"], more)).out, /needs a person/);
  const no = await typed(l, [["Type yes", "y\r"]], ["sessions", "share", "last"], more);
  assert.match(no.out, /fine[^]*nothing was shared/);
  assert.ok(!existsSync(join(l.root, "called")));
  const yes = await typed(l, [["Type yes", "yes\r"]], ["sessions", "share", "last"], more);
  assert.match(yes.out, /gist\.example\/1/);
  assert.doesNotMatch(readFileSync(join(l.root, "called"), "utf8"), /public/);
});

test("Claude and Codex sessions are taken over", async (t) => {
  const l = await lab(t, [{ say: "blue" }]);
  const claude = join(l.root, "claude");
  const folder = join(claude, "projects", l.src.replaceAll(/[^A-Za-z0-9]/g, "-"));
  mkdirSync(folder, { recursive: true });
  const say = (type, content, more) => ({
    type,
    cwd: l.src,
    message: { role: type, content },
    ...more,
  });
  writeFileSync(
    join(folder, "abc.jsonl"),
    lines([
      { type: "mode" },
      say("user", "<command-name>/x</command-name>"),
      say("user", "which colour?"),
      say("assistant", [
        { type: "thinking", thinking: "hmm" },
        { type: "tool_use", name: "Bash" },
      ]),
      say("user", [{ type: "tool_result", content: "out" }]),
      say("assistant", [{ type: "text", text: "blue" }]),
      say("user", "aside", { isSidechain: true }),
    ]),
  );
  const env = { CLAUDE_CONFIG_DIR: claude, CODEX_HOME: join(l.root, "codex") };
  const name = (await run(l, ["sessions", "import", "claude"], env)).out.split("\n")[0];
  const turns = readFileSync(join(desk(l, name), "turns.jsonl"), "utf8")
    .trim()
    .split("\n")
    .map(JSON.parse);
  assert.deepEqual(
    turns.map((x) => [x.asked, x.said]),
    [["which colour?", "blue"]],
  );
  // It has no server yet; ours is the only one a test may ask.
  const file = join(desk(l, name), "chat.json");
  writeFileSync(file, JSON.stringify({ ...JSON.parse(readFileSync(file, "utf8")), url: l.url }));
  await l.pipe("sure?\n", "--resume", name);
  assert.match(l.asked[0].body.messages.at(-1).content, /which colour\?[^]*blue[^]*sure\?$/);

  const day = join(l.root, "codex/sessions/2026/12/24");
  mkdirSync(day, { recursive: true });
  const item = (role, text) => ({
    type: "response_item",
    payload: { type: "message", role, content: [{ type: "input_text", text }] },
  });
  writeFileSync(
    join(day, "rollout-1.jsonl"),
    lines([
      { type: "session_meta", payload: { cwd: l.src } },
      item("developer", "rules"),
      item("user", "# AGENTS.md instructions"),
      item("user", "count"),
      item("assistant", "one"),
    ]),
  );
  const codex = (await run(l, ["sessions", "import", "codex"], env)).out.split("\n")[0];
  assert.match((await run(l, ["sessions", "show", codex])).out, /count[^]*one/);
  assert.doesNotMatch((await run(l, ["sessions", "show", codex])).out, /rules|AGENTS/);
});

test("an Antigravity session is taken over, without its helpers", async (t) => {
  const l = await lab(t, [{ say: "blue" }]);
  const agy = join(l.root, "gemini", "antigravity-cli");
  const id = "conv-1";
  const logs = join(agy, "brain", id, ".system_generated", "logs");
  mkdirSync(logs, { recursive: true });
  writeFileSync(
    join(logs, "transcript_full.jsonl"),
    lines([
      {
        type: "USER_INPUT",
        content: "<USER_REQUEST>\nwhich colour?\n</USER_REQUEST>\nlocal time: noon",
      },
      { type: "PLANNER_RESPONSE", content: "blue", thinking: "look" },
      { type: "GENERIC", source: "MODEL", content: "Created At: now\nignored tool output" },
    ]),
  );
  const helper = "conv-helper";
  mkdirSync(join(agy, "brain", helper, ".system_generated", "logs"), { recursive: true });
  writeFileSync(
    join(agy, "brain", helper, ".system_generated", "logs", "transcript_full.jsonl"),
    lines([{ type: "USER_INPUT", content: "<USER_REQUEST>\nhelper only\n</USER_REQUEST>" }]),
  );
  execFileSync("sqlite3", [
    join(agy, "conversation_summaries.db"),
    `CREATE TABLE conversation_summaries (conversation_id TEXT, title TEXT, preview TEXT, step_count INTEGER, last_modified_time TEXT, workspace_uris TEXT, parent_conversation_id TEXT);
     INSERT INTO conversation_summaries VALUES ('${id}', 'colours', 'which colour?', 3, '2026-12-24', '${JSON.stringify([`file://${l.src}`])}', '');
     INSERT INTO conversation_summaries VALUES ('${helper}', 'helper', 'helper only', 1, '2026-12-25', '${JSON.stringify([`file://${l.src}`])}', '${id}');`,
  ]);
  const env = { ANTIGRAVITY_GEMINI_DIR: join(l.root, "gemini") };
  const name = (await run(l, ["sessions", "import", "agy"], env)).out.split("\n")[0];
  const shown = (await run(l, ["sessions", "show", name])).out;
  assert.match(shown, /which colour\?[^]*blue/);
  assert.doesNotMatch(shown, /helper only|local time|ignored tool/);
  const file = join(desk(l, name), "chat.json");
  writeFileSync(file, JSON.stringify({ ...JSON.parse(readFileSync(file, "utf8")), url: l.url }));
  await l.pipe("sure?\n", "--resume", name);
  assert.match(l.asked[0].body.messages.at(-1).content, /which colour\?[^]*blue[^]*sure\?$/);
  const again = await run(l, ["chat", "--from-agy"], env);
  assert.equal(again.code, 0, again.out);
});

test("a chat that was killed is taken up where it was", async (t) => {
  const l = await lab(t, [{ say: "work", hang: true, cut: true }, { say: "done now" }]);
  const child = spawn(BIN, ["chat", l.src, "--model", "m", "--url", l.url, "--say", "build it"], {
    env: l.env,
  });
  await until(() => l.asked.length === 1);
  const busy = await run(l, ["chat", l.src, "--restore"]);
  assert.match(busy.out, /no chat of .* was cut off/);
  child.kill("SIGKILL");
  await once(child, "close");
  const r = await run(l, ["chat", l.src, "--restore"]);
  assert.match(r.out, /done now/);
  assert.match(l.asked[1].body.messages.at(-1).content, /cut off[^]*build it$/);
  assert.match((await run(l, ["chat", l.src, "--restore"])).out, /no chat of/);
});

test("another terminal watches a chat and says something into it", async (t) => {
  const l = await lab(t, [
    { calls: [["bash", { command: "sleep 2; echo ok" }]] },
    { say: "turned" },
  ]);
  const chat = l.pipe("start\n");
  await until(() => l.asked.length === 1);
  const watching = run(l, ["sessions", "watch", "last"]);
  await until(() => readdirSync(desk(l, l.state()[0])).includes("asking"));
  assert.match((await run(l, ["sessions", "say", "last", "go", "left"])).out, /sent/);
  assert.match((await chat).out, /› go left/);
  assert.ok(l.asked[1].body.messages.some((m) => m.role === "user" && m.content === "go left"));
  assert.match((await watching).out, /› start[^]*turned/);
  assert.match((await run(l, ["sessions", "say", "last", "x"])).out, /is not open/);
});

test("cleaning only names what is old, and spares what is pinned or in use", async (t) => {
  const l = await lab(t, []);
  await l.pipe("old\n");
  await l.pipe("pinned\n/pin\n");
  await l.pipe("new\n");
  const all = l.state();
  const past = new Date(Date.now() - 100 * 86_400_000);
  for (const n of all.slice(0, 2)) {
    for (const f of readdirSync(desk(l, n))) utimesSync(join(desk(l, n), f), past, past);
    utimesSync(desk(l, n), past, past);
  }
  const dry = await run(l, ["sessions", "clean"]);
  assert.match(dry.out, /old\n1 older than 90 days/);
  assert.equal(l.state().length, 3);
  assert.match((await run(l, ["sessions", "clean", "--yes"])).out, /deleted 1/);
  assert.deepEqual(l.state(), all.slice(1));
});

test("a chat gets a title of its own when that is asked for", async (t) => {
  const l = await lab(t, [{ say: "a" }, { say: '"Short name"' }]);
  mkdirSync(l.env.AGENT_CONFIG, { recursive: true });
  writeFileSync(join(l.env.AGENT_CONFIG, "config.json"), '{"chat": {"titles": "cheap"}}');
  await l.pipe("a long question\nand more\n");
  assert.equal(l.asked[1].body.model, "cheap");
  assert.equal(l.asked.length, 3);
  assert.match((await run(l, ["sessions"])).out, / Short name\n/);
});

test("remarks written in the editor reach the model with the lines they are about", async (t) => {
  const l = await lab(t, [{ say: "1. cut\n2. sew" }, { say: "better" }, { say: "done" }]);
  const git = (...a) =>
    execFileSync("git", ["-c", "user.name=P", "-c", "user.email=p@x.y", ...a], { cwd: l.src });
  git("add", ".");
  git("commit", "-qm", "one");
  writeFileSync(join(l.src, "greet.txt"), "hallo\n");
  const editor = join(l.root, "editor");
  writeFileSync(editor, '#!/bin/sh\n[ -e "$0.off" ] || printf "\\n>> why this?\\n" >> "$1"\n');
  chmodSync(editor, 0o755);
  const r = await l.type(
    [
      ["›", "/plan make a coat\r"],
      ["plan mode", "/plan-review\r"],
      ["better", "/annotate\r"],
      ["done", "/quit\r"],
    ],
    { EDITOR: editor, VISUAL: "" },
  );
  assert.equal(r.code, 0, r.err);
  assert.match(
    l.asked[1].body.messages.at(-1).content,
    /I changed your plan[^]*2\. sew\n>> why this\?/,
  );
  assert.match(l.asked[2].body.messages.at(-1).content, /\+hallo\n\s*>> why this\?/);
});

test("a chat is recorded and played again", async (t) => {
  const l = await lab(t, [{ say: "on tape" }]);
  const keys = [
    ["›", "hi\r"],
    ["on tape", "/quit\r"],
  ];
  const words = ["sessions", "record", "tape", l.src, "--model", "m", "--url", l.url];
  await typed(l, keys, words);
  assert.match((await typed(l, [], ["sessions", "play", "tape"])).out, /on tape/);
  // With no file named it is the newest recording.
  assert.match((await typed(l, [], ["play"])).out, /on tape/);
});

test("the model goes back to a mark, or starts afresh, with its findings only", async (t) => {
  const context = (action, text) => ({ calls: [["context", { action, text }]] });
  const l = await lab(t, [
    context("rewind", "x"),
    context("mark"),
    { calls: [["read", { path: "greet.txt" }]] },
    context("rewind", "It says hello."),
    context("fresh", "All is known."),
    { say: "done" },
    { say: "again" },
  ]);
  await l.pipe("look\nmore\n");
  const sent = (k) => l.asked[k].body.messages.slice(1).map((m) => m.content ?? "");
  assert.match(sent(1).at(-1), /no mark/);
  assert.ok(sent(3).some((x) => x.includes("hello\n") || /1\thello/.test(x)));
  assert.equal(sent(4).length, 6);
  assert.match(sent(4).at(-1), /went back[^]*It says hello\.$/);
  assert.equal(sent(5).length, 2);
  assert.match(sent(5)[0], /look$/);
  assert.match(sent(5)[1], /afresh[^]*All is known\.$/);
  // What was kept is what is sent the next time.
  assert.equal(sent(6).length, 4);
  assert.equal(l.talk().length, 5);
});
