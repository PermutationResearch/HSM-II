// omp's key actions with the chords they have out of the box, through a real
// terminal. The clipboard tools are stand-ins.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { promisify } from "node:util";
import { BIN, lab } from "./chat-bench.mjs";

const PROMPT = "› ";
const ESC = String.fromCharCode(27);
const ctrl = (code) => String.fromCharCode(code);
const WORD_BACK = ctrl(23);
const [LINE_START, LINE_END, YANK, UNDO, REDO, JUMP] = [1, 5, 25, 31, 30, 29].map(ctrl);
const NEW_LINE = "\n";
const CTRL_ENTER = ESC + "[13;5u";
const said = (l) => l.asked.map((a) => a.body.messages.at(-1).content);
const config = (l, name, text) => {
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(join(l.root, "config", name), text);
};
const tool = (l, name, body) => {
  const bin = join(l.root, "bin");
  mkdirSync(bin, { recursive: true });
  writeFileSync(join(bin, name), `#!/bin/sh\n${body}\n`, { mode: 0o755 });
  return { PATH: `${bin}:${process.env.PATH}`, WAYLAND_DISPLAY: "" };
};
const base64 = (text) => Buffer.from(text).toString("base64");

test("the editor's words, kill ring, undo, jumps and rows", async (t) => {
  const l = await lab(t, []);
  const lines = [
    // Cut two words, put the last cut back, then the one before it.
    "alpha beta" + WORD_BACK + WORD_BACK + YANK + ESC + "y" + "!",
    // Two steps back, one forward again.
    "one two" + UNDO + UNDO + REDO,
    // To the next c, and back to the last a.
    "abcabc" + LINE_START + JUMP + "c" + "X" + LINE_END + ESC + JUMP + "a" + "Y",
    // Word right from the start, then cut the word after.
    "hello big world" + LINE_START + ESC + "f" + ESC + "d",
    // Word left by Alt-B and by Ctrl-Left.
    "red green blue" + ESC + "b" + "_" + ESC + "[1;5D" + ESC + "[1;5D" + "^",
    // Up and Page Up move by rows of the draft.
    "ab" + NEW_LINE + "cd" + ESC + "[A" + "X",
    "ef" + NEW_LINE + "gh" + ESC + "[5~" + "Z" + ESC + "[6~" + "W",
  ];
  const r = await l.type([...lines.map((keys) => [PROMPT, keys + "\r"]), [PROMPT, "\x04"]]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.deepEqual(said(l), [
    "beta!",
    "one",
    "abXcYabc",
    "hello world",
    "red ^green _blue",
    "abX\ncd",
    "efZ\nghW",
  ]);
});

test("copying the line or the draft, pasting text, and drawing anew", async (t) => {
  const l = await lab(t, []);
  const env = {
    ...tool(l, "xclip", "printf 'from the clipboard'"),
    PBPASTE_BIN: join(l.root, "bin", "xclip"),
  };
  const r = await l.type(
    [
      [PROMPT, "top" + NEW_LINE + "low" + ESC + "L" + ESC + "C"],
      ["copied 7", ESC + "l"],
      [ESC + "[2J", ctrl(21) + ESC + "V"],
      ["from the clipboard", "\r"],
      ["tokens", "\x04"],
    ],
    env,
  );
  assert.equal(r.code, 0, r.err + r.out);
  assert.ok(r.out.includes(`${ESC}]52;c;${base64("low")}`), "the line");
  assert.ok(r.out.includes(`${ESC}]52;c;${base64("top\nlow")}`), "the draft");
  assert.deepEqual(said(l), ["top\nfrom the clipboard"]);
});

test("a follow-up waits for the answer, and can be taken back", async (t) => {
  const l = await lab(t, [{ say: "started ", later: ["done"], wait: 2000 }]);
  // Keep the PTY trigger contiguous while the answer is still in flight.
  config(l, "config.json", JSON.stringify({ display: { shimmer: "disabled" } }));
  const r = await l.type([
    [PROMPT, "go\r"],
    ["Ctrl-C stops", "queued" + CTRL_ENTER + "held" + ctrl(17) + ESC + "[1;3A"],
    ["done", "!\r", 1],
    ["tokens", "\x04", 1],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.deepEqual(said(l), ["go", "queued", "held!"]);
});

test("models are picked and cycled, and thinking cycled", async (t) => {
  const l = await lab(t, []);
  config(l, "config.json", JSON.stringify({ chat: { cycle: ["m", "m-large"] } }));
  config(l, "keybindings.yml", "app.model.cycleBackward: Alt+z\n");
  const r = await l.type([
    [PROMPT, ESC + "p"],
    ["Model ·", ESC + "[B"],
    ["m-large", "\r"],
    ["model: m-large", ESC + "z"],
    ["model: m", ctrl(16)],
    ["model: m-large", ESC + "m"],
    ["Model ·", ESC],
    [PROMPT, ESC + "[Z"],
    ["thinking: minimal", ESC + "[Z"],
    ["thinking: low", "go\r"],
    ["tokens", "\x04"],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.equal(l.asked[0].body.model, "m-large");
  assert.equal(l.asked[0].body.reasoning_effort, "low");
});

test("modelRoleStorage session gives a role for this run only", async (t) => {
  const l = await lab(t, []);
  config(l, "config.json", JSON.stringify({ modelRoleStorage: "session" }));
  const r = await l.type([
    [PROMPT, "/model roles\r"],
    ["Model ·", "\r"],
    ["Role for", ESC + "[B"],
    ["› smol", "\r"],
    ["for this run only", "\x04"],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.match(r.out, /smol: /);
  assert.doesNotMatch(readFileSync(join(l.root, "config", "config.json"), "utf8"), /smol/);
});

test("modelRoleStorage project keeps a role for this folder, in the person's settings", async (t) => {
  const l = await lab(t, []);
  config(l, "config.json", JSON.stringify({ modelRoleStorage: "project" }));
  const pick = [
    [PROMPT, "/model roles\r"],
    ["Model ·", "\r"],
    ["Role for", ESC + "[B"],
    ["› smol", "\r"],
  ];
  const r = await l.type([...pick, ["for this folder only", "\x04"]]);
  assert.equal(r.code, 0, r.err + r.out);
  const kept = JSON.parse(readFileSync(join(l.root, "config", "config.json"), "utf8"));
  assert.deepEqual(Object.values(kept.folderRoles), [{ smol: "m" }]);
  assert.equal(kept.modelRoles, undefined);
  assert.ok(!existsSync(join(l.src, ".agent", "config.json")));
  // A later chat in this folder has it, one in another folder does not.
  const list = [
    [PROMPT, "/model roles\r"],
    ["Model ·", "\r"],
    ["Role for", ESC],
    [PROMPT, "\x04"],
  ];
  assert.match((await l.type(list)).out, /smol m/);
  kept.folderRoles = { "/elsewhere": { smol: "m" } };
  config(l, "config.json", JSON.stringify(kept));
  assert.doesNotMatch((await l.type(list)).out, /smol m/);
});

test("Alt-P picks a model for this chat only", async (t) => {
  const l = await lab(t, []);
  const r = await l.type([
    [PROMPT, ESC + "p"],
    ["Model ·", ESC + "[B"],
    ["m-large", "\r"],
    ["model: m-large", "go\r"],
    ["tokens", "\x04"],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  await l.pipe("again\n");
  assert.deepEqual(
    l.asked.map((a) => a.body.model),
    ["m-large", "m"],
  );
});

test("Alt-M gives a model a role, saved as `config set` saves it", async (t) => {
  const l = await lab(t, []);
  const r = await l.type([
    [PROMPT, ESC + "m"],
    ["Model ·", ESC + "[B"],
    ["m-large", "\r"],
    ["Role for m-large", "\r"],
    ["default: m-large", "go\r"],
    ["tokens", "\x04"],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  const file = join(l.root, "config", "config.json");
  assert.equal(JSON.parse(readFileSync(file, "utf8")).modelRoles.default, "m-large");
  // A new chat that names no model starts on it.
  const next = promisify(execFile)(BIN, ["chat", l.src, "--url", l.url], { env: l.env });
  next.child.stdin.end("again\n");
  await next;
  assert.deepEqual(
    l.asked.map((a) => a.body.model),
    ["m-large", "m-large"],
  );
});

test("Ctrl-Enter approves, and a question folds and takes a note", async (t) => {
  const l = await lab(t, [
    { calls: [["bash", { command: "echo approved" }]] },
    { calls: [["ask", { question: "Which way?", choices: ["east", "west"] }]] },
    { say: "fine" },
  ]);
  config(l, "config.json", JSON.stringify({ chat: { approve: "always" } }));
  const r = await l.type([
    [PROMPT, "go\r"],
    ["y yes", CTRL_ENTER],
    ["Which way?", "y"],
    ["your own words", ESC + "h"],
    ["(hidden", ESC + "h"],
    ["west", "N"],
    ["a note to go with", "slowly\r"],
    ["", "2\r", 0.8],
    ["tokens", "\x04"],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  const results = l.asked[2].body.messages.filter((m) => m.role === "tool").map((m) => m.content);
  assert.match(results[0], /approved/);
  assert.match(results[1], /west[^]*note: slowly/);
});

test("the list of chats pins and deletes, with its keys where keybindings.yml puts them", async (t) => {
  const l = await lab(t, []);
  await l.pipe("first chat\n");
  await l.pipe("second chat\n");
  config(l, "keybindings.yml", "tui.select.down: Alt+j\napp.session.pin: Alt+o\n");
  const before = l.state().length;
  const r = await l.type([
    [PROMPT, "/resume\r"],
    ["Go to ·", ESC + "j"],
    ["Go to ·", ESC + "o"],
    // Unpinned by the usual chord, Alt-Shift-K: the list comes back without a mark.
    ["* ", ESC + "K"],
    ["Go to ·", ESC + "[3~"],
    ["Delete ", ESC + "j"],
    ["yes, delete it", "\r"],
    ["Go to ·", ESC],
    [PROMPT, "\x04"],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.doesNotMatch(r.out.slice(r.out.lastIndexOf("Go to ·")), /\* /, "unpinned");
  assert.equal(
    l.state().length,
    before - 1,
    "one deleted; this one, with nothing said, is not kept",
  );
});

test("tool calls go from detailed to concise to hidden", async (t) => {
  const call = { calls: [["bash", { command: "echo tool-said-this" }]] };
  const l = await lab(t, [call, { say: "one" }, call, { say: "two" }, call, { say: "three" }]);
  config(l, "keybindings.yml", "app.tools.toggleVisibility: Alt+v\n");
  const r = await l.type([
    [PROMPT, "a\r"],
    ["tokens", ESC + "v"],
    ["tool calls: concise", "b\r"],
    ["tokens", ESC + "v"],
    ["tool calls: hidden", "c\r"],
    ["tokens", "\x04"],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  const [first, rest] = r.out.split("tool calls: concise");
  const [second, third] = rest.split("tool calls: hidden");
  assert.match(first, /echo tool-said-this[^]*  tool-said-this/);
  assert.match(second, /bash .*echo tool-said-this/);
  assert.doesNotMatch(second, /  tool-said-this/);
  assert.doesNotMatch(third, /tool-said-this/);
});

test("the keys of a list move as keybindings.yml says", async (t) => {
  const l = await lab(t, []);
  // A second apart: chats are listed by the second they began in.
  for (const text of ["first chat\n", "second chat\n", "third chat\n"]) {
    await l.pipe(text);
    await new Promise((done) => setTimeout(done, 1000));
  }
  config(
    l,
    "keybindings.yml",
    [
      "tui.select.pageDown: Alt+n",
      "tui.select.pageUp: Alt+u",
      "tui.select.down: Alt+j",
      "tui.select.up: Alt+i",
      "tui.select.confirm: Alt+y",
      "tui.select.cancel: Alt+z",
    ].join("\n"),
  );
  const r = await l.type([
    [PROMPT, "/resume\r"],
    ["Go to ·", ESC + "z"],
    [PROMPT, "/resume\r"],
    // To the end, back to the top, down two and up one: the second chat.
    ["Go to ·", ESC + "n"],
    ["Go to ·", ESC + "u"],
    ["Go to ·", ESC + "j"],
    ["Go to ·", ESC + "j"],
    ["Go to ·", ESC + "i"],
    ["Go to ·", ESC + "y"],
    ["second chat", "\x04", 0.8],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.match(r.out, /› second chat\x1b\[0m\r\n\r\n  ok/);
});

test("history search, a new chat and a pasted picture, from chords of one's own", async (t) => {
  const l = await lab(t, [{ say: "one" }, { say: "two" }]);
  config(
    l,
    "keybindings.yml",
    "app.history.search: Alt+r\napp.session.new: Alt+n\napp.clipboard.pasteImage: Alt+v\n",
  );
  // Never the person's own clipboard: a program stands in for it.
  const env = tool(l, "picture", 'printf PNG > "$1"; echo ok');
  env.PICTURE_PASTE_BIN = join(l.root, "bin", "picture");
  const r = await l.type(
    [
      [PROMPT, "remember me\r"],
      ["tokens", ESC + "r"],
      ["remember me", ESC, 0.6],
      ["", ESC + "v", 0.6],
      ["@/", "\x15", 0.6],
      ["", ESC + "n", 0.4],
      ["", "fresh\r", 0.8],
      ["two", "\x04", 0.8],
    ],
    env,
  );
  assert.equal(r.code, 0, r.err + r.out);
  assert.doesNotMatch(
    JSON.stringify(l.asked[1].body.messages.slice(1)),
    /remember me/,
    "forgotten",
  );
});
