// Settings and keys of the screen that had no test of their own.

import test from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdirSync, readdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { stripVTControlCharacters } from "node:util";

import { BIN, lab, PTY } from "./chat-bench.mjs";

const PROMPT = "› ";
const ESC = "\x1b";
const mouse = (button, x, y, end = "M") => `${ESC}[<${button};${x};${y}${end}`;
const rows = Array.from({ length: 60 }, (_, i) => `row${String(i + 1).padStart(2, "0")}`);

function set(l, value, keys) {
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(join(l.root, "config", "config.json"), JSON.stringify(value));
  if (keys) writeFileSync(join(l.root, "config", "keybindings.yml"), keys);
}

// One chat in a terminal under `value`, with what the stand-in model says.
async function chat(t, value, steps, replies = [], keys = undefined, args = [], env = {}) {
  const l = await lab(t, replies);
  set(l, value, keys);
  const r = await l.type(steps, ...args, env);
  assert.equal(r.code, 0, r.err + r.out);
  return { l, out: r.out };
}

const QUIT = [[PROMPT, "\x04", 0.6]];
const ANSWERED = [
  [PROMPT, "go\r"],
  ["tokens", "\x04", 0.8],
];
const count = (text, mark) => text.split(mark).length - 1;

test("statusLine.segmentOptions shapes the model, path and time segments", async (t) => {
  const line = async (segment, segmentOptions, compactThinkingLevel) => {
    const statusLine = {
      leftSegments: [segment],
      rightSegments: [],
      segmentOptions,
      compactThinkingLevel,
    };
    return await chat(t, { chat: { think: "high" }, statusLine }, QUIT);
  };
  assert.match((await line("model", {})).out, /m ◕/);
  assert.match((await line("model", {}, false)).out, /m \(high\)/);
  const bare = await line("model", { model: { showThinkingLevel: false } });
  assert.doesNotMatch(bare.out, /\(high\)|◕/);
  const short = await line("path", {});
  assert.ok(!short.out.includes(`m · ${short.l.src}`));
  const long = await line("path", { path: { maxLength: 500 } });
  // The end of a long path may lie past the edge of the screen.
  assert.match(long.out, /\x1b\[2m\/\S*\/\.agent-chat-test-/);
  assert.match((await line("time", {})).out, /\d\d:\d\d\x1b/);
  const clock = await line("time", { time: { format: "12h", showSeconds: true } });
  assert.match(clock.out, /\d\d:\d\d:\d\d [AP]M/);
});

const full = (tui) => ({ tui: { screen: "fullscreen", ...tui } });
const long = [{ say: rows.join("\n\n") }];
const drag = mouse(0, 1, 1) + mouse(32, 4, 1) + mouse(0, 4, 1, "m");
const beforeLeaving = (out) => out.slice(0, out.indexOf(`${ESC}[?1049l`));
const lastFrame = (out) => beforeLeaving(out).split(`${ESC}[?25l${ESC}[H`).at(-1);

test("tui.copyOnSelect off leaves a drag uncopied until Alt-C", async (t) => {
  const off = full({ copyOnSelect: false });
  const left = await chat(
    t,
    off,
    [
      [PROMPT, "go\r"],
      ["tokens", drag],
      ["", "\x04", 0.8],
    ],
    long,
  );
  assert.doesNotMatch(left.out, /\x1b\]52;/);
  const asked = await chat(
    t,
    off,
    [
      [PROMPT, "go\r"],
      ["tokens", drag],
      ["", `${ESC}c`, 0.5],
      ["\x1b]52;", "\x04", 0.3],
    ],
    long,
  );
  assert.match(asked.out, /\x1b\]52;c;/);
});

test("tui.fullscreenMouse off leaves the mouse to the terminal", async (t) => {
  const { out } = await chat(t, full({ fullscreenMouse: false }), ANSWERED, long);
  assert.match(out, /\x1b\[\?1049h/);
  assert.doesNotMatch(out, /\x1b\[\?1002h/);
});

test("tui.scrollbar is drawn, taken away, and pressed to move", async (t) => {
  const steps = [
    [PROMPT, "go\r"],
    ["tokens", mouse(0, 60, 1) + mouse(0, 60, 1, "m"), 0.5],
    ["", "\x04", 0.8],
  ];
  const on = await chat(t, full({}), steps, long);
  assert.match(on.out, /┃/);
  assert.match(lastFrame(on.out), /row01/);
  const off = await chat(t, full({ scrollbar: false }), steps, long);
  assert.doesNotMatch(off.out, /┃/);
  assert.doesNotMatch(lastFrame(off.out), /row01/);
});

test("tui.wheelLines 0 moves farther the faster the wheel turns", async (t) => {
  const steps = [
    [PROMPT, "go\r"],
    ["tokens", mouse(64, 1, 1).repeat(30), 0.5],
    ["", "\x04", 0.8],
  ];
  const one = await chat(t, full({ wheelLines: 1 }), steps, long);
  assert.doesNotMatch(lastFrame(one.out), /row01/);
  const fast = await chat(t, full({ wheelLines: 0 }), steps, long);
  assert.match(lastFrame(fast.out), /row01/);
});

test("a question is marked as waiting on the person, and unmarked after", async (t) => {
  const replies = [{ calls: [["ask", { question: "Which way?" }]] }, { say: "east then" }];
  const steps = [
    [PROMPT, "go\r"],
    ["Which way?", "east\r", 0.3],
    ["tokens", "\x04", 0.8],
  ];
  const status = await chat(t, { terminal: { programStatus: true } }, steps, replies);
  assert.match(status.out, /state=blocked[^]*state=working[^]*state=done/);
  const title = await chat(t, { terminal: { programStatus: false } }, steps, replies);
  assert.match(title.out, /\x1b\]2;! Which way\?/);
});

const slow = [{ say: "", wait: 1200, later: ["answer"] }];
// The bench says it is a terminal that reads Program Status; this one is not.
const OTHER = { TERN_PANE: undefined, TERM_PROGRAM: "other" };
const SPUN = /\x1b\]2;[⠂⠒⠲⠶⠖] Agent/;

test("tui.titleState spins the title while the model works, unless off", async (t) => {
  // The title carries the state only where Program Status is not read.
  const terminal = { programStatus: false };
  const on = await chat(t, { terminal }, ANSWERED, slow, undefined, [], OTHER);
  assert.match(on.out, SPUN);
  const off = await chat(
    t,
    { terminal, tui: { titleState: false } },
    ANSWERED,
    slow,
    undefined,
    [],
    OTHER,
  );
  assert.doesNotMatch(off.out, /\x1b\]2;/);
});

// The shimmer moves ANSI colour sequences through the middle of these words.
const frames = (out) => count(stripVTControlCharacters(out), "Ctrl-C stops");

test("tui.motion reduced turns the spinner slower and leaves the title still", async (t) => {
  const terminal = { programStatus: false };
  const moving = await chat(t, { terminal }, ANSWERED, slow, undefined, [], OTHER);
  const reduced = await chat(
    t,
    { terminal, tui: { motion: "reduced" } },
    ANSWERED,
    slow,
    undefined,
    [],
    OTHER,
  );
  assert.match(moving.out, SPUN);
  assert.ok(
    frames(reduced.out) > 0 && frames(reduced.out) * 2 <= frames(moving.out),
    `${frames(reduced.out)} and ${frames(moving.out)}`,
  );
  assert.doesNotMatch(reduced.out, SPUN);
});

test("--max-fps holds the frames of the working line back", async (t) => {
  const run = async (fps) => {
    const args = ["--spinner-interval", "16", "--max-fps", fps];
    return frames((await chat(t, {}, ANSWERED, slow, undefined, args)).out);
  };
  const [few, many] = [await run("2"), await run("60")];
  assert.ok(few > 0 && few * 3 <= many, `${few} and ${many}`);
});

test("display.requestStatusDelaySeconds also says of a stall after the first words", async (t) => {
  const replies = [{ say: "begun\n\n", wait: 2600, later: ["ended"] }];
  const { out } = await chat(t, { display: { requestStatusDelaySeconds: 1 } }, ANSWERED, replies);
  assert.match(stripVTControlCharacters(out), /begun[^]*nothing from the provider for 1s[^]*ended/);
});

test("autocompleteMaxVisible says how many commands are offered", async (t) => {
  const offered = async (autocompleteMaxVisible) => {
    const steps = [
      [PROMPT, "/s", 0.5],
      ["", "\x03\x04", 0.8],
    ];
    const { out } = await chat(t, { autocompleteMaxVisible }, steps);
    return new Set(out.match(/  \x1b\[2m\/[a-z-]+/g)).size;
  };
  const [few, many] = [await offered(3), await offered(12)];
  assert.ok(few === 3 && many > 3, `${few} and ${many}`);
});

test("composer.predictionTimeoutMs drops a prediction that comes late", async (t) => {
  const meanwhile = () => new Promise((r) => setTimeout(r, 900));
  const replies = [{ say: "It is fixed." }, { say: "run the tests", meanwhile }];
  const steps = [
    [PROMPT, "fix it\r"],
    ["tokens", "\x04", 2],
  ];
  const run = async (predictionTimeoutMs) => {
    const composer = { predictions: true, predictionTimeoutMs };
    return (await chat(t, { composer }, steps, replies)).out;
  };
  assert.match(await run(15000), /run the tests/);
  assert.doesNotMatch(await run(100), /run the tests/);
});

test("an emoji is offered by its Unicode name", async (t) => {
  const steps = [
    [PROMPT, ":slightly_smil", 0.3],
    ["", "\x03\x04", 0.8],
  ];
  const { out } = await chat(t, {}, steps);
  assert.match(out, /:slightly_smiling_face 🙂/);
});

test("Alt-T goes through the views of tool calls, beside Ctrl-Shift-O", async (t) => {
  const { out } = await chat(t, {}, [
    [PROMPT, `${ESC}t`],
    ["tool calls: concise", "\x04"],
  ]);
  assert.match(out, /tool calls: concise/);
});

test("a chord of one's own for app.session.tree opens the tree", async (t) => {
  await chat(
    t,
    {},
    [
      [PROMPT, "hi\r"],
      ["answer", `${ESC}j`, 0.5],
      ["Go to", ESC],
      [PROMPT, "\x04", 0.5],
    ],
    [{ say: "answer" }],
    "app.session.tree: Alt+j\n",
  );
});

test("with omp's defaults the next question is predicted", async (t) => {
  const meanwhile = () => new Promise((r) => setTimeout(r, 200));
  const replies = [{ say: "It is fixed." }, { say: "run the tests", meanwhile }];
  const steps = [
    // omp's defaults draw its curved prompt.
    ["╰─", "fix it\r"],
    ["run the tests", "\x03\x04", 0.5],
  ];
  await chat(t, { defaults: { set: "omp" }, memory: { kind: "off" } }, steps, replies);
});

test("--prepaint shows the prompt before the chat has started", async (t) => {
  const early = async (args) => (await chat(t, {}, QUIT, [], undefined, args)).out;
  assert.match(await early(["--prepaint", "on"]), /^› \r\x1b\[K/);
  assert.doesNotMatch(await early([]), /^› /);
});

test("display.collapseCompacted clears what was summed up", async (t) => {
  const steps = [
    [PROMPT, "first\r"],
    ["tokens", "second\r", 0.5],
    ["two", "/compact soft\r", 0.8],
    [PROMPT, "\x04", 1.5],
  ];
  const replies = [{ say: "one" }, { say: "two" }, { say: "SUMMARY" }];
  const run = async (collapseCompacted) =>
    (await chat(t, { display: { collapseCompacted } }, steps, replies)).out;
  assert.match(await run(true), /\x1b\[3J[^\r]*summed up/);
  assert.doesNotMatch(await run(false), /\x1b\[3J/);
});

test("tui.resizeScrollback rebuild prints the talk again at the new width", async (t) => {
  // The bench's driver, where the step RESIZE makes the terminal wider.
  const driver = PTY.replace(
    "os.write(fd,keys.pop(0)[1].encode());due=None",
    'k=keys.pop(0)[1];due=None\n        if k=="RESIZE": fcntl.ioctl(fd,termios.TIOCSWINSZ,struct.pack("HHHH",24,90,0,0))\n        else: os.write(fd,k.encode())',
  );
  const run = async (resizeScrollback) => {
    const l = await lab(t, [{ say: "the answer" }]);
    set(l, { tui: { resizeScrollback } });
    const steps = [
      [PROMPT, "hi\r"],
      ["tokens", "RESIZE", 0.5],
      ["", "\x04", 1.2],
    ];
    const words = [BIN, "chat", l.src, "--url", l.url, "--model", "m"];
    const child = spawn("python3", ["-c", driver, JSON.stringify(steps), ...words], { env: l.env });
    let out = "";
    child.stdout.setEncoding("utf8").on("data", (x) => (out += x));
    assert.equal(await new Promise((done) => child.on("close", done)), 0, out);
    return out;
  };
  assert.match(await run("rebuild"), /\x1b\[3J[^]*› [^\r]*hi[^]*the answer/);
  assert.doesNotMatch(await run(""), /\x1b\[3J/);
});

test("omp's defaults show the prompt early, unless --prepaint off", async (t) => {
  const early = async (args) =>
    (
      await chat(
        t,
        { defaults: { set: "omp" }, memory: { kind: "off" } },
        [["╰─", "\x04"]],
        [],
        undefined,
        args,
      )
    ).out;
  assert.match(await early([]), /^› /);
  assert.doesNotMatch(await early(["--prepaint", "off"]), /^› /);
});

test("what is printed again holds the calls of a turn", async (t) => {
  const replies = [
    { calls: [["bash", { command: "echo marker-call" }]] },
    { say: "all seen" },
    { say: "two" },
    { say: "SUMMARY" },
  ];
  const l = await lab(t, replies);
  set(l, { tui: { resizeScrollback: "rebuild" }, display: { toolActivity: "detailed" } });
  const driver = PTY.replace(
    "os.write(fd,keys.pop(0)[1].encode());due=None",
    'k=keys.pop(0)[1];due=None\n        if k=="RESIZE": fcntl.ioctl(fd,termios.TIOCSWINSZ,struct.pack("HHHH",24,90,0,0))\n        else: os.write(fd,k.encode())',
  );
  const typed = [
    [PROMPT, "look\r"],
    ["all seen", "RESIZE", 0.8],
    ["", "\x04", 1.2],
  ];
  const words = [BIN, "chat", l.src, "--url", l.url, "--model", "m", "--yolo"];
  const child = spawn("python3", ["-c", driver, JSON.stringify(typed), ...words], { env: l.env });
  let out = "";
  child.stdout.setEncoding("utf8").on("data", (x) => (out += x));
  assert.equal(await new Promise((done) => child.on("close", done)), 0, out);
  // The call, what it gave, and the answer.
  assert.match(
    stripVTControlCharacters(out.slice(out.indexOf("\x1b[3J"))),
    /● bash\r?\n +\$ echo marker-call\r?\n +✓ done · 1 line[^]*\n +marker-call\r?\n[^]*all seen/,
  );
});

test("the usage, collab, stream and tree segments draw what there is to tell", async (t) => {
  const statusLine = { leftSegments: ["usage", "collab", "tree"], rightSegments: ["stream"] };
  const none = await chat(t, { statusLine }, QUIT);
  assert.doesNotMatch(none.out, /LIVE|STREAM|branch|left/);
  // A server that tells what is left of a key, a shared chat that two watch, and
  // a live broadcast of this folder with one watcher.
  let l;
  const watched = () => {
    const state = join(l.root, "state");
    for (const chat of readdirSync(state).filter((n) => n.startsWith("chat-")))
      writeFileSync(join(state, chat, "viewers"), "2");
    mkdirSync(join(state, "shared"), { recursive: true });
    const share = { id: "s", pid: process.pid, desk: "", root: l.src, people: ["eve"] };
    writeFileSync(join(state, "shared", "s.json"), JSON.stringify(share));
  };
  const replies = [{ say: "one", meanwhile: watched }, { say: "two" }];
  replies.key = { data: { usage: 7.5, limit: 10 } };
  l = await lab(t, replies);
  const providers = { it: { url: l.url, key_env: "AGENT_API_KEY", usage: "openrouter" } };
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(join(l.root, "config", "config.json"), JSON.stringify({ providers, statusLine }));
  const r = await l.type(
    [
      [PROMPT, "go\r"],
      ["one", "/fork\r", 1],
      [PROMPT, "on\r", 1],
      ["two", "\x04", 1],
    ],
    "--model",
    "it/a",
  );
  assert.match(r.out, /75% of credits/);
  assert.match(r.out, /LIVE 2/);
  assert.match(r.out, /STREAM 1/);
  assert.match(r.out, /branch 2\/2/);
});

test("symbolPreset ascii draws the program's own marks in ascii", async (t) => {
  const steps = [
    [PROMPT.replace("›", ">"), "go\r"],
    ["looked ›", "\x04", 1],
  ];
  const l = await lab(t, [{ calls: [["read", { path: "greet.txt" }]] }, { say: "looked ›" }]);
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(
    join(l.root, "config", "config.json"),
    JSON.stringify({ chat: { symbolPreset: "ascii" } }),
  );
  const r = await l.type(steps);
  assert.equal(r.code, 0, r.err + r.out);
  assert.match(r.out, /\*[^\n]*read /);
  assert.doesNotMatch(r.out.replaceAll("looked ›", ""), /[●⎿›]/);
});

test("omp's own values of confirmExit, confirmClear and doubleEscapeAction are taken", async (t) => {
  const { out } = await chat(
    t,
    { input: { confirmExit: "off", confirmClear: "off" }, doubleEscapeAction: "rewind" },
    QUIT,
  );
  assert.doesNotMatch(out, /input\.confirm|doubleEscapeAction is/);
});

test("symbolPreset ascii also holds on a full screen, for the box and for a question", async (t) => {
  const l = await lab(t, [{ calls: [["bash", { command: "touch made" }]] }, { say: "done ok" }]);
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(
    join(l.root, "config", "config.json"),
    JSON.stringify({
      chat: { symbolPreset: "ascii" },
      composer: { shape: "box" },
      tui: { screen: "fullscreen" },
      tools: { approvalMode: "always-ask" },
    }),
  );
  const r = await l.type([
    ["+-", "go\r"],
    ["y yes", "n\r", 0.5],
    ["done ok", "\x04", 1],
    ["", "\x04", 0.5],
  ]);
  assert.match(r.out, /\+-/);
  assert.match(r.out, /y yes - a always this/);
  assert.doesNotMatch(r.out, /[╭╮╰╯│─┃›●⎿]/);
});
