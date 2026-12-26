// The chat beyond talking: what it knows, asks, remembers and goes back to.
//   blood build -o agent && node --test chat-more.test.mjs
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import test from "node:test";
import { BIN, lab } from "./chat-bench.mjs";

const put = (root, files) => {
  for (const [name, text] of Object.entries(files)) {
    mkdirSync(dirname(join(root, name)), { recursive: true });
    writeFileSync(join(root, name), text);
  }
};
const last = (l, k = -1) => l.asked.at(k).body.messages.at(-1).content;
const system = (l) => l.asked[0].body.messages[0].content;
const names = (l) => l.asked[0].body.tools.map((t) => t.function.name);

test("instructions come from the person, the project, imports and folders above", async (t) => {
  const l = await lab(t, []);
  put(l.root, {
    "config/AGENTS.md": "OWN-RULE",
    "src/AGENTS.md": "PROJECT-RULE",
    "src/CLAUDE.md": "@AGENTS.md\nCLAUDE-RULE see @docs/more.md and @../secret.txt",
    "src/docs/more.md": "IMPORTED-RULE",
    "src/pkg/AGENTS.md": "DEEP-RULE",
    "secret.txt": "STOLEN",
    "src/.agent/RULES.md": "ALWAYS-RULE",
  });
  await l.pipe("one\ntwo\n");
  const s = system(l);
  for (const w of ["OWN-RULE", "PROJECT-RULE", "CLAUDE-RULE", "IMPORTED-RULE"])
    assert.equal(s.split(w).length, 2, `${w} once`);
  assert.match(s, /rules of their own[^]*- pkg\/AGENTS\.md/);
  assert.ok(!s.includes("STOLEN") && !s.includes("DEEP-RULE"));
  assert.match(last(l), /ALWAYS-RULE[^]*two$/);
});

test("a system prompt can be replaced or added to", async (t) => {
  const l = await lab(t, []);
  put(l.root, { "config/SYSTEM.md": "BE A POET in {root}", "config/APPEND_SYSTEM.md": "ADDED" });
  await l.pipe("a\n");
  assert.equal(system(l), `BE A POET in ${l.src}\n\nADDED`);
  const m = await lab(t, []);
  await m.pipe("a\n", "--system", "SHORT");
  assert.equal(system(m), "SHORT");
});

test("the person's skills and commands work, with words put in", async (t) => {
  const l = await lab(t, []);
  put(l.root, {
    "config/skills/tidy/SKILL.md": "---\ndescription: Tidy up\n---\nTIDY-TEXT",
    "config/skills/tidy/extra.txt": "EXTRA",
    "config/commands/greet.md": "---\ndescription: Say hello\n---\nHello $1, all: $ARGUMENTS.",
    "src/.claude/commands/team/ship.md": "Ship it",
  });
  const r = await l.pipe("/greet Ann Bob\n/team:ship now\n/tidy\n/commands\n/skills\n");
  assert.match(system(l), /- tidy: Tidy up/);
  assert.equal(last(l, 0), "Hello Ann, all: Ann Bob.");
  assert.equal(last(l, 1), "Ship it\n\nnow");
  assert.match(last(l, 2), /skill tidy with the `skill` tool/);
  assert.match(r.out, /\/greet {2}Say hello/);
  const m = await lab(t, [
    { calls: [["skill", { name: "tidy" }]] },
    { calls: [["skill", { name: "tidy", file: "extra.txt" }]] },
    { calls: [["skill", { name: "tidy", file: "../../AGENTS.md" }]] },
  ]);
  put(m.root, {
    "config/skills/tidy/SKILL.md": "TIDY-TEXT",
    "config/skills/tidy/extra.txt": "EXTRA",
    "config/AGENTS.md": "x",
  });
  await m.pipe("a\n");
  assert.equal(last(m, 1), "TIDY-TEXT");
  assert.equal(last(m, 2), "EXTRA");
  assert.match(last(m, 3), /^Failed: .*has no file/);
});

test("settings: files, profiles, and what a project may not decide", async (t) => {
  const l = await lab(t, []);
  const run = (...a) => spawnSync(BIN, ["config", ...a], { env: l.env, encoding: "utf8" });
  assert.equal(run("chat.think", "low").status, 0);
  assert.equal(run("chat.request", '{"temperature":0.5}').status, 0);
  assert.equal(run("chat.think").stdout, "low\n");
  assert.match(run().stdout, /"chat": \{\n {4}"think": "low"/);
  put(l.root, {
    "config/profiles/deep.json": '{"think":"high"}',
    "src/.agent/config.json":
      '{"network":"all","web":true,"approve":"never","url":"http://127.0.0.1:1/v1"}',
  });
  const r = await l.pipe("a\n");
  assert.equal(l.asked[0].body.reasoning_effort, "low");
  assert.equal(l.asked[0].body.temperature, 0.5);
  assert.match(r.out, /no network/);
  assert.ok(!names(l).includes("web_search"));
  await l.pipe("a\n", "--profile", "deep");
  assert.equal(l.asked[1].body.reasoning_effort, "high");
  assert.equal(run("chat.think", "--unset").status, 0);
  const cleared = run("chat.think");
  assert.equal(cleared.status, 0, cleared.stderr);
  assert.equal(cleared.stdout, "(not set)\n");
  assert.deepEqual(JSON.parse(run("get", "chat.think", "--json").stdout), {
    key: "chat.think",
    value: null,
    source: "default",
  });
});

test("in a terminal: leave is asked, remembered, and refused with a reason", async (t) => {
  const l = await lab(t, [
    { calls: [["bash", { command: "echo A1 > one" }]] },
    { calls: [["bash", { command: "echo A1 > one" }]] },
    { calls: [["write", { path: "two", content: "x" }]] },
    { calls: [["read", { path: "greet.txt" }]] },
    { say: "ok" },
  ]);
  const r = await l.type(
    [
      ["› ", "go\r"],
      ["Run: echo A1", "a"],
      ["write two", "use three\r"],
      ["35 out", "\u0004"],
    ],
    "--approve",
    "changes",
  );
  assert.equal(r.code, 0, r.err + r.out);
  assert.equal(r.out.split("Run: echo A1").length, 2, "asked once");
  assert.ok(existsSync(join(l.src, "one")) && !existsSync(join(l.src, "two")));
  assert.match(last(l, 3), /did not allow this\. They said: use three/);
  assert.match(last(l, 4), /hello/);
});

test("without anyone there, what needs leave is not done; rules hold for each command", async (t) => {
  const l = await lab(t, [
    { calls: [["bash", { command: "echo ok; rm greet.txt" }]] },
    { calls: [["bash", { command: "echo fine" }]] },
    { calls: [["bash", { command: "echo fine && touch x" }]] },
  ]);
  put(l.root, {
    "config/config.json": '{"approve":"changes","allow":["echo *"]}',
    "src/.agent/config.json": '{"deny":["rm *"]}',
  });
  await l.pipe("go\n");
  assert.match(last(l, 1), /Blocked: the settings do not allow `rm greet\.txt`/);
  assert.equal(last(l, 2), "fine\n");
  assert.match(last(l, 3), /nobody to give it/);
  assert.ok(existsSync(join(l.src, "greet.txt")) && !existsSync(join(l.src, "x")));
});

test("the model asks the person, also from an engine's own tool server", async (t) => {
  const l = await lab(t, [
    { calls: [["ask", { question: "Which colour?", choices: ["red", "blue"] }]] },
    { say: "ok" },
  ]);
  const r = await l.type([
    ["› ", "go\r"],
    ["2  blue", "2\r"],
    ["out", "\u0004"],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.equal(last(l, 1), "blue");

  const program = join(l.root, "claude");
  writeFileSync(
    program,
    `#!/usr/bin/env python3
import json,subprocess,sys
a=sys.argv; c=json.loads(a[a.index("--mcp-config")+1])["mcpServers"]["agent"]
p=subprocess.Popen([c["command"]]+c["args"],stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True)
p.stdin.write(json.dumps({"id":1,"method":"tools/call","params":{"name":"ask","arguments":{"question":"Sure?"}}})+"\\n"); p.stdin.flush()
said=json.loads(p.stdout.readline())["result"]["content"][0]["text"]
print(json.dumps({"type":"result","subtype":"success","result":"GOT "+said,"session_id":"s-1"}))
print(json.dumps({"type":"x"}),file=open(${JSON.stringify(join(l.root, "said"))},"w"))
open(${JSON.stringify(join(l.root, "said"))},"w").write(said)
`,
    { mode: 0o755 },
  );
  const c = await l.type(
    [
      ["› ", "go\r"],
      ["Sure?", "very\r"],
      ["state=done", ""],
      ["› ", "\u0004"],
    ],
    "--engine",
    "claude",
    { CLAUDE_BIN: program },
  );
  assert.equal(c.code, 0, c.err + c.out);
  assert.equal(readFileSync(join(l.root, "said"), "utf8"), "very");
});

test("a long talk is summed up, and the whole of it stays on disk", async (t) => {
  const l = await lab(t, [
    { say: "ONE" },
    { say: "TWO" },
    { say: "THE-SUMMARY" },
    { say: "THREE" },
  ]);
  const r = await l.pipe("first\nsecond\n/compact the names\nthird\n");
  assert.match(last(l, 2), /what is needed to go on[^]*Above all: the names$/);
  assert.ok(!l.asked[2].body.tools);
  const m = l.asked[3].body.messages;
  assert.deepEqual(
    m.map((x) => x.role),
    ["system", "user", "user"],
  );
  assert.match(m[1].content, /THE-SUMMARY/);
  assert.match(r.out, /summed up/);
  assert.equal(l.talk().length, 3);
  assert.match(readFileSync(join(l.root, "state", l.state()[0], "talk-0.jsonl"), "utf8"), /first/);
});

test("it sums up by itself when the memory is full, or the server says so", async (t) => {
  const long = (n) => Array.from({ length: n }, (_, k) => `line ${k} of the answer`).join("\n");
  const l = await lab(t, [{ say: long(3500) }, { say: "SUM" }, { say: "TWO" }]);
  put(l.root, { "config/config.json": '{"context":100}' });
  await l.pipe("a\nb\nc\n");
  assert.match(l.asked[1].body.messages.at(-1).content, /what is needed to go on|^b$/);
  const m = await lab(t, [
    { say: long(3500) },
    { say: "z" },
    { status: 400, body: '{"error":{"code":"context_length_exceeded"}}' },
    { say: "SUM" },
    { say: "DONE" },
  ]);
  const r = await m.pipe("a\nb\nc\n");
  assert.match(r.out, /summing up[^]*DONE/);
  const end = m.asked.at(-1).body.messages;
  assert.match(end[1].content, /SUM/);
  assert.equal(end.at(-1).content, "c");
  assert.equal(m.talk().filter((x) => x.content === "c").length, 1);
});

test("back to a question, a handoff, titles, the tree and searching chats", async (t) => {
  const l = await lab(t, [{ say: "ONE" }, { say: "TWO" }, { say: "NEW" }]);
  await l.pipe("first\nsecond\n/title Main work\n/back 2\nother\n/title Side\n");
  assert.deepEqual(l.asked[2].body.messages.map((m) => m.content).slice(1), [
    "first",
    "ONE",
    "other",
  ]);
  const r = await l.pipe("/tree\n/chats second\n", "--resume", l.state().sort().at(-1));
  assert.match(r.out, /\(Main work\) you: first[^]*\(Side\) you: other[^]*you: second/);
  assert.match(r.out, /\/tree NUMBER[^]*Main work/);
  const m = await lab(t, [{ say: "ONE" }, { say: "THE-BRIEF" }, { say: "ok" }]);
  await m.pipe("first\n/handoff\ngo on\n");
  const got = m.asked[2].body.messages;
  assert.equal(got.length, 2);
  assert.match(got[1].content, /THE-BRIEF[^]*go on$/);
  assert.equal(m.state().length, 2);
});

test("a goal is worked for until its proof holds", async (t) => {
  const l = await lab(t, [
    { say: "GOAL REACHED" },
    { calls: [["bash", { command: "touch done.txt" }]] },
    { say: "now GOAL REACHED" },
  ]);
  const r = await l.pipe("/goal make the file -- test -e done.txt\n");
  assert.match(last(l, 1), /not reached: `test -e done\.txt` ends with \[exit 1\]/);
  assert.match(r.out, /goal reached: test -e done\.txt/);
  assert.equal(l.asked.length, 3);
});

test("the same is asked again a number of times; an aside leaves no trace", async (t) => {
  const l = await lab(t, []);
  await l.pipe("/loop 3 tick\n");
  assert.deepEqual(
    l.asked.map((_, k) => last(l, k)),
    ["tick", "tick", "tick"],
  );
  const m = await lab(t, [{ say: "ONE" }, { say: "ASIDE" }, { say: "TWO" }]);
  const r = await m.pipe("first\n/btw what time\nsecond\n");
  assert.match(r.out, /ASIDE/);
  assert.deepEqual(m.asked[2].body.messages.map((x) => x.content).slice(1), [
    "first",
    "ONE",
    "second",
  ]);
});

test("another model takes over when one cannot answer, or after the first edit", async (t) => {
  const l = await lab(t, [{ status: 400, body: "down" }, { say: "HERE" }]);
  put(l.root, { "config/config.json": '{"fallback":["spare"]}' });
  const r = await l.pipe("a\n");
  assert.match(r.out, /trying spare[^]*HERE/);
  assert.equal(l.asked[1].body.model, "spare");
  const m = await lab(t, [{ calls: [["write", { path: "x", content: "1" }]] }, { say: "ok" }]);
  put(m.root, { "config/config.json": '{"edit_model":"cheap"}' });
  await m.pipe("a\nb\n");
  assert.deepEqual(
    m.asked.map((a) => a.body.model),
    ["m", "cheap", "m"],
  );
});

test("the list of steps is shown; notes and the rest of the desk are out of the model's reach", async (t) => {
  const l = await lab(t, [
    {
      calls: [
        ["todo", { op: "init", items: ["dig", "plant"] }],
        ["todo", { op: "done", task: "dig" }],
      ],
    },
    { calls: [["context_notes", { text: "- remember me\n" }]] },
    { calls: [["context_notes", {}]] },
    { calls: [["bash", { command: "echo x > $TMPDIR/../leaves.json" }]] },
  ]);
  const r = await l.pipe("a\n/todo\n");
  assert.match(r.out, /✓ dig\n {2}▸ plant/);
  assert.equal(last(l, 3), "- remember me\n");
  assert.match(last(l, 4), /not permitted|Read-only/);
});

test("a fleeting chat leaves nothing, an export can be a page, /context shows shares", async (t) => {
  const l = await lab(t, [{ say: "<b>1</b>" }]);
  const r = await l.pipe("a\n/export page.html\n/context\n/usage\n", "--fleeting", "--say", "zero");
  assert.equal(last(l, 0), "zero");
  assert.equal(l.state().length, 0);
  const page = readFileSync(join(l.src, "page.html"), "utf8");
  assert.match(page, /&lt;b&gt;1/);
  assert.match(r.out, /% {2}instructions[^]*107 tokens in the last request/);
});

test("a second model looks at every change once", async (t) => {
  const l = await lab(t, [
    { calls: [["write", { path: "new.txt", content: "1" }]] },
    { say: "did" },
    { say: "mended" },
  ]);
  const program = join(l.root, "claude");
  writeFileSync(
    program,
    `#!/bin/sh\necho "$@" >> ${join(l.root, "seen")}\necho '{"result":"{\\"correct\\":false,\\"summary\\":\\"s\\",\\"findings\\":[{\\"priority\\":1,\\"file\\":\\"new.txt\\",\\"line\\":1,\\"title\\":\\"WRONG\\",\\"why\\":\\"w\\"}]}","session_id":"s","total_cost_usd":0.01}'\n`,
    { mode: 0o755 },
  );
  l.env.CLAUDE_BIN = program;
  const before = execFileSync("git", ["status", "--porcelain"], { cwd: l.src, encoding: "utf8" });
  const r = await l.pipe("a\n", "--advisor", "claude");
  assert.match(readFileSync(join(l.root, "seen"), "utf8"), /new\.txt/);
  assert.match(last(l), /claude looked at your change[^]*WRONG/, r.out + r.err);
  assert.match(before, /\?\? greet/);
  assert.match(
    execFileSync("git", ["status", "--porcelain"], { cwd: l.src, encoding: "utf8" }),
    /\?\? new\.txt/,
    "the index is not touched",
  );
  assert.ok(readdirSync(join(l.root, "state")).length > 0);
});

test("thoughts are shown, unless hidden", async (t) => {
  const l = await lab(t, [
    { think: "HIDDEN", say: "one" },
    { think: "MUSING on\n\u0007it", say: "two" },
  ]);
  const r = await l.pipe("/thoughts\na\n/thoughts\nb\n");
  assert.ok(!r.out.includes("HIDDEN"));
  assert.match(r.out, /MUSING on\nit\n[^]*two/);
});

test("a chat can have a few tools, or none", async (t) => {
  const l = await lab(t, []);
  await l.pipe("a\n", "--tools", "read,glob");
  assert.deepEqual(names(l), ["read", "glob"]);
  await l.pipe("a\n", "--tools", "none");
  assert.ok(!("tools" in l.asked[1].body));
});

/** A chat of three questions, with a second way taken from question 2. */
async function branched(t, more = []) {
  const steps = ["A1", "A2", "A3", "B2", ...more].map((say) => ({ say }));
  const l = await lab(t, steps);
  await l.pipe("one\ntwo\nthree\n/back 2\ntwo again\n");
  const last = () => l.state().sort().at(-1);
  return { ...l, last };
}
const contents = (a) => a.body.messages.slice(1).map((m) => m.content);

test("the tree shows every branch, names places, and goes to any of them", async (t) => {
  const l = await branched(t, ["C1", "D1"]);
  const r = await l.pipe(
    "/label good idea\n/tree\n/tree labels\n/tree branches\n",
    "--resume",
    l.last(),
  );
  const rows = r.out.split("\n").filter((x) => /^ +\d+ {2}/u.test(x));
  assert.deepEqual(
    rows.slice(0, 8).map((x) => x.replace(/^ +/u, "")),
    [
      "1  • you: one",
      "2  • agent: A1",
      "3  •   you: two again",
      "4  •   [good idea] agent: B2",
      "5    you: two",
      "6    agent: A2",
      "7    you: three",
      "8    agent: A3",
    ],
  );
  assert.match(rows[8], /4 .*good idea/);
  assert.equal(rows.length, 9 + 4);
  // The answer to question 2 of the other branch: on from there.
  await l.pipe("/tree 6\nfrom A2\n", "--resume", l.last());
  assert.deepEqual(contents(l.asked.at(-1)), ["one", "A1", "two", "A2", "from A2"]);
  // The end of a branch is that chat itself, and a question comes back to be changed.
  const chats = l.state().length;
  const end = await l.pipe("/tree 4\n/tree 4\n/tree 1\n", "--resume", l.last());
  assert.match(end.out, /you are there/);
  assert.match(end.out, /^one$/m);
  assert.equal(l.state().length, chats);
});

test("what came of a branch can be taken along", async (t) => {
  const l = await branched(t, ["SUMMARY", "E1", "E2"]);
  await l.pipe("/tree 8 sum the costs\ngo on\nand more\n", "--resume", l.last());
  assert.match(l.asked[4].body.messages.at(-1).content, /Above all: the costs/);
  assert.match(contents(l.asked[5]).at(-1), /We also went another way[^]*SUMMARY\n\ngo on$/);
  assert.equal(contents(l.asked[6]).at(-1), "and more");
});

test("branch_summary says whether leaving a branch asks, and how much it may take", async (t) => {
  const l = await branched(t, ["F1", "SUMMARY"]);
  put(l.root, { "config/config.json": '{"branch_summary":{"enabled":false}}' });
  const r = await l.type(
    [
      ["› ", "/tree 8\r"],
      ["› ", "\u0004"],
    ],
    "--resume",
    l.last(),
  );
  assert.equal(r.code, 0, r.err + r.out);
  assert.ok(!r.out.includes("And what you leave"), r.out);
  put(l.root, {
    "config/config.json": '{"chat":{"context":1000},"branch_summary":{"reserve_tokens":1000}}',
  });
  const long = "zq ".repeat(3000);
  for (const [reserve, kept] of [
    [16_384, true],
    [1000, false],
  ]) {
    const m = await lab(
      t,
      ["A1", "A2", "A3", "B2", "SUMMARY", "E1"].map((say) => ({ say })),
    );
    await m.pipe(`${long}\ntwo\nthree\n/back 2\ntwo again\n`);
    put(m.root, {
      "config/config.json": JSON.stringify({
        chat: { context: reserve === 1000 ? 1500 : 100_000 },
        compaction: { enabled: false },
        branch_summary: { reserve_tokens: reserve },
      }),
    });
    await m.pipe("/tree 8 sum\ngo on\n", "--resume", m.state().sort().at(-1));
    const sum = m.asked[4].body.messages;
    assert.equal(
      sum.some((x) => String(x.content).startsWith("zq zq")),
      kept,
    );
  }
});

test("loop.mode says what happens between the rounds of /loop", async (t) => {
  for (const [mode, seen] of [
    ["prompt", ["ask", "A1", "ask"]],
    ["reset", ["ask"]],
  ]) {
    const l = await lab(t, [{ say: "A1" }, { say: "A2" }]);
    put(l.root, { "config/config.json": JSON.stringify({ loop: { mode } }) });
    await l.pipe("/loop 2 ask\n");
    assert.deepEqual(contents(l.asked[1]), seen);
  }
});

test("a made title is made anew after so many questions, never one you gave", async (t) => {
  const l = await lab(t, [
    { say: "A1" },
    { say: "Doors" },
    { say: "A2" },
    { say: "A3" },
    { say: "Gates" },
    { say: "A4" },
    { say: "A5" },
  ]);
  put(l.root, {
    "config/config.json": JSON.stringify({
      title: { generator: "fork", icons: "emoji", refresh_after_prompts: 2 },
    }),
  });
  await l.pipe("one\ntwo\nthree\n/title mine\nfour\nfive\n");
  const asked = l.asked.map((x) => x.body.messages.at(-1).content);
  assert.match(asked[1], /Head it with one fitting emoji, a space, a short code/);
  assert.match(asked[4], /It is called: Doors/);
  assert.equal(asked.filter((x) => x.startsWith("Give this talk")).length, 2);
});

test("an answer with nothing to read is gone on from once, if asked for", async (t) => {
  for (const [word, asked] of [
    ["off", 1],
    ["on", 2],
  ]) {
    const l = await lab(t, [{ say: "" }, { say: "" }, { say: "x" }]);
    put(l.root, {
      "config/config.json": JSON.stringify({ features: { unexpected_stop_detection: word } }),
    });
    await l.pipe("go\n");
    assert.equal(l.asked.length, asked);
  }
});

test("plan.autosave keeps the plan that is carried out", async (t) => {
  const l = await lab(t, [{ say: "THE PLAN" }, { say: "done" }]);
  put(l.root, {
    "config/config.json": JSON.stringify({ plan: { autosave: true, autosave_dir: "kept" } }),
  });
  await l.pipe("/plan-go make a door\n");
  const dir = join(l.src, "kept");
  assert.equal(readFileSync(join(dir, readdirSync(dir)[0]), "utf8"), "THE PLAN\n");
});

test("the todo list stands with the input, and goes when it is closed", async (t) => {
  for (const [todoClearDelay, gone] of [
    [1, true],
    [-1, false],
  ]) {
    const l = await lab(t, [
      { calls: [["todo", { op: "init", items: ["paint the door"] }]] },
      { calls: [["todo", { op: "done", task: "paint the door" }]] },
      { say: "painted" },
    ]);
    put(l.root, { "config/config.json": JSON.stringify({ tasks: { todoClearDelay } }) });
    // The last step only waits: the list goes after a second.
    const r = await l.type([
      ["› ", "go\r"],
      ["painted", ""],
      ["Todo 1/1", ""],
      ["NEVER-SHOWN", ""],
    ]);
    const after = r.out.slice(r.out.lastIndexOf("Todo 1/1"));
    assert.match(r.out, /\[x\] paint the door/);
    // Drawn again without it: the prompt comes once more, with no list after it.
    assert.equal(after.includes("› "), gone, JSON.stringify(after));
  }
});

test("in a terminal the tree is searched, labelled and followed", async (t) => {
  const l = await branched(t, ["F1"]);
  put(l.root, { "config/config.json": '{"branch_summary":{"enabled":true}}' });
  const r = await l.type(
    [
      ["› ", "/tree\r"],
      // It opens on the branches, as omp's does; Alt-A shows every place.
      ["showing branches", "\u001ba"],
      ["showing all", "L"],
      ["none takes it away", "mine\r"],
      ["[mine]", "three"],
      ["three", "\r"],
      ["And what you leave", "\r"],
      ["› three", "!\r"],
      ["7 out", "\u0004"],
    ],
    "--resume",
    l.last(),
  );
  assert.equal(r.code, 0, r.err + r.out);
  // Both branches can be seen before any filter is changed: where each ends.
  const opened = r.out.slice(r.out.indexOf("showing branches"), r.out.indexOf("showing all"));
  assert.match(opened, /└─● [^\n]*agent: B2/);
  assert.match(opened, /└─● [^\n]*agent: A3/);
  assert.match(opened, /├─┬ split after: /);
  assert.deepEqual(contents(l.asked.at(-1)), ["one", "A1", "two", "A2", "three!"]);
});

test("in the tree Shift+Enter takes a summary along without asking", async (t) => {
  const l = await branched(t, ["what was left", "F1"]);
  put(l.root, { "config/config.json": '{"branch_summary":{"enabled":true}}' });
  const r = await l.type(
    [
      ["› ", "/tree\r"],
      ["showing branches", "\u001ba"],
      ["showing all", "three"],
      ["three", "\u001b[13;2u"],
      ["› three", "!\r"],
      ["7 out", "\u0004"],
    ],
    "--resume",
    l.last(),
  );
  assert.equal(r.code, 0, r.err + r.out);
  assert.doesNotMatch(r.out, /And what you leave/);
  assert.match(JSON.stringify(l.asked.at(-1).body), /what was left/);
});

test("wait ends when a line is typed, and the line reaches the model", async (t) => {
  const l = await lab(t, [
    { calls: [["bash", { command: "sleep 20", background: true }]] },
    { calls: [["wait", {}]] },
    { say: "heard" },
    { say: "ok" },
  ]);
  const r = await l.type([
    ["› ", "go\r"],
    ["wait", "hurry up\r"],
    ["heard", "\u0004"],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.equal(l.asked[2].body.messages.at(-2).content, "Wait interrupted by message.");
  assert.match(last(l, 2), /hurry up/);
});

test("a new list of steps asks for a new title, unless refresh_on_replan is off", async (t) => {
  const init = (item) => ({ calls: [["todo", { op: "init", items: [item] }]] });
  for (const [refresh_on_replan, titles] of [
    [true, 2],
    [false, 1],
  ]) {
    const l = await lab(t, [
      init("dig"),
      { say: "A1" },
      { say: "Doors" },
      init("plant"),
      { say: "A2" },
      { say: "Gates" },
    ]);
    put(l.root, {
      "config/config.json": JSON.stringify({ title: { generator: "fork", refresh_on_replan } }),
    });
    await l.pipe("one\ntwo\n");
    const asked = l.asked.map((x) => String(x.body.messages.at(-1).content));
    assert.equal(asked.filter((x) => x.startsWith("Give this talk")).length, titles);
  }
});
