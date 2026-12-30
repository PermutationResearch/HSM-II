// `tui.screen: fullscreen`, driven as a person would through a real terminal.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, lab, PTY } from "./chat-bench.mjs";

const PROMPT = "› ";
const ESC = String.fromCharCode(27);
const rows = Array.from({ length: 60 }, (_, i) => `row${String(i + 1).padStart(2, "0")}`);
const settings = (l, tui, more = {}) => {
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(
    join(l.root, "config", "config.json"),
    JSON.stringify({ tui: { screen: "fullscreen", ...tui }, ...more }),
  );
};
const mouse = (button, x, y, end = "M") => `${ESC}[<${button};${x};${y}${end}`;
const after = (text, mark) => text.slice(text.lastIndexOf(mark) + mark.length);

test("fullscreen scrolls by key and wheel, and leaves the talk behind", async (t) => {
  const l = await lab(t, [{ say: rows.join("\n\n") }]);
  settings(l, {});
  const r = await l.type([
    [PROMPT, "go\r"],
    ["tokens", ESC + "[1;5H"],
    ["row01", ESC + "[1;5F"],
    ["row60", ESC + "[5~" + ESC + "[5~"],
    ["row31", mouse(65, 1, 1) + mouse(65, 1, 1)],
    ["row42", "\x04"],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.match(r.out, /\x1b\[\?1049h/);
  assert.match(r.out, /\x1b\[\?1002h/);
  assert.match(after(r.out, ESC + "[?1049l"), /row01[^]*row60/, "the talk is printed on leaving");
});

test("with exitTranscript off nothing is printed on leaving", async (t) => {
  const l = await lab(t, [{ say: "hidden-answer" }]);
  settings(l, { exitTranscript: false });
  const r = await l.type([
    [PROMPT, "go\r"],
    ["tokens", "\x04"],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.doesNotMatch(after(r.out, ESC + "[?1049l"), /hidden-answer/);
});

test("a drag copies, Alt-/ searches, and Ctrl-O and Ctrl-T open what is folded", async (t) => {
  const l = await lab(t, [
    { think: "quiet-musing", calls: [["read", { path: "z.txt" }]] },
    { say: "the zebra answered" },
  ]);
  settings(l, {}, { chat: { hide_thinking: true } });
  writeFileSync(join(l.src, "z.txt"), "stripes-inside\n");
  const r = await l.type([
    [PROMPT, "go\r"],
    ["tokens", mouse(0, 1, 1) + mouse(32, 4, 1) + mouse(0, 4, 1, "m")],
    ["copied", ESC + "/zeb"],
    [ESC + "[7mzeb", ESC],
    [PROMPT, "\x0f"],
    ["stripes-inside", "\x14"],
    [PROMPT, "\x14"],
    ["quiet-musing", "\x04"],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  const copied = r.out.match(/\x1b\]52;c;([A-Za-z0-9+/=]+)\x07/)[1];
  assert.equal(Buffer.from(copied, "base64").toString(), "m in");
});

test("killed, a chat still gives the terminal back", async (t) => {
  const l = await lab(t, []);
  settings(l, {});
  // Under a shell, as in a person's terminal: the chat does not own the terminal.
  const run = [
    "-c",
    PTY,
    "[]",
    "/bin/sh",
    "-c",
    '"$0" "$@"; sleep 2',
    BIN,
    "chat",
    l.src,
    "--model",
    "m",
    "--url",
    l.url,
  ];
  const child = spawn("python3", run, { env: { ...l.env, TERM: "xterm" } });
  t.after(() => child.kill());
  let out = "";
  child.stdout.setEncoding("utf8").on("data", (d) => (out += d));
  const closed = once(child, "close");
  await new Promise((done) => setTimeout(done, 3000));
  execFileSync("pkill", ["-9", "-f", `^[^ ]*agent chat ${l.src}`]);
  await closed;
  const left = after(out, ESC + "[?1049h");
  assert.match(left, /\x1b\[\?2004l\x1b\[\?1049l\x1b\[\?25h/, out);
});

test("the window scrolls while an answer arrives, and stays where it was put", async (t) => {
  const l = await lab(t, [
    { say: rows.join("\n\n"), later: ["\n\nLATE-ROW\n\n", "end"], wait: 2000 },
  ]);
  settings(l, {});
  const r = await l.type([
    [PROMPT, "go\r"],
    ["row55", ESC + "[1;5H"],
    ["above the newest", ESC + "[1;5F", 3],
    ["LATE-ROW", ""],
    ["tokens", "\x04"],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  const scrolled = r.out.slice(r.out.indexOf("above the newest"));
  const held = scrolled.slice(0, scrolled.indexOf("LATE-ROW"));
  assert.match(r.out, /above the newest[^]*LATE-ROW/);
  assert.match(held, /\x1b\[2J/, "Ctrl-End draws the newest again");
  assert.match(r.out, /row01/);
});

test("a question in the middle of a turn keeps the full screen", async (t) => {
  const l = await lab(t, [{ calls: [["ask", { question: "Which way?" }]] }, { say: "east then" }]);
  settings(l, {});
  const r = await l.type([
    [PROMPT, "go\r"],
    ["Which way?", "east\r"],
    ["tokens", "\x04"],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.equal(r.out.split(ESC + "[?1049l").length, 2, "left once, at the end");
});

test("two presses take the word, three the row", async (t) => {
  const l = await lab(t, [{ say: "alpha beta-gamma delta" }]);
  settings(l, {});
  const click = (x) => mouse(0, x, 5) + mouse(0, x, 5, "m");
  const r = await l.type([
    [PROMPT, "go\r"],
    ["tokens", click(10) + click(10)],
    ["copied", click(10)],
    [ESC + "]52", "\x04", 0.5],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  const copied = [...r.out.matchAll(/\x1b\]52;c;([A-Za-z0-9+/=]+)\x07/g)].map((m) =>
    Buffer.from(m[1], "base64").toString(),
  );
  assert.deepEqual(copied, ["beta-gamma", "  alpha beta-gamma delta"]);
});

test("keybindings.yml moves the keys of the window", async (t) => {
  const l = await lab(t, [{ say: rows.join("\n\n") }]);
  settings(l, {});
  writeFileSync(
    join(l.root, "config", "keybindings.yml"),
    [
      "app.transcript.top: alt+q",
      "app.transcript.selectDown: alt+j",
      "app.transcript.selectLineEnd: alt+l",
      "app.transcript.copySelection: alt+y",
    ].join("\n"),
  );
  const r = await l.type([
    [PROMPT, "go\r"],
    ["tokens", ESC + "q"],
    ["row05", ESC + "j" + ESC + "l" + ESC + "y"],
    ["copied", "\x04"],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  const copied = r.out.match(/\x1b\]52;c;([A-Za-z0-9+/=]+)\x07/)[1];
  assert.match(Buffer.from(copied, "base64").toString(), /^m in [^]*help/);
});

test("every other key of the window does its work from a chord of one's own", async (t) => {
  const l = await lab(t, [{ say: rows.join("\n\n") }]);
  settings(l, {});
  const names = {
    a: "lineDown",
    s: "lineUp",
    d: "halfPageDown",
    f: "halfPageUp",
    g: "pageDown",
    h: "previousPrompt",
    i: "nextPrompt",
    j: "selectDown",
    k: "selectUp",
    l: "selectLineEnd",
    m: "selectLineStart",
    n: "selectRight",
    o: "selectLeft",
    r: "clearSelection",
    y: "copySelection",
    q: "top",
    t: "bottom",
  };
  writeFileSync(
    join(l.root, "config", "keybindings.yml"),
    Object.entries(names)
      .map(([key, name]) => `app.transcript.${name}: alt+${key}`)
      .join("\n"),
  );
  const keys = (letters) => [...letters].map((x) => ESC + x).join("");
  const steps = [
    // The row at the top of the window, read by marking it: from the top,
    "q",
    "qaaaa",
    "qaaaaaaaass",
    "qd",
    "qddf",
    "qg",
    // and from the bottom, by requests.
    "th",
    "qi",
  ].map((moves) => moves + "ly");
  // A mark's far end: three to the right and one back, down, up and to a line's start.
  steps.push("qnnnnoy", "qjjjy", "qjjjkmy");
  const r = await l.type([
    [PROMPT, "go\r"],
    ...steps.map((moves, at) => [at ? "copied" : "tokens", keys("r" + moves), at ? 0.3 : 1]),
    // With the mark cleared there is nothing to copy.
    ["copied", keys("ry") + "\x04", 0.5],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  const copies = [...r.out.matchAll(/\x1b\]52;c;([A-Za-z0-9+/=]+)\x07/g)].map((m) =>
    Buffer.from(m[1], "base64")
      .toString()
      // A long folder folds the header into more rows.
      .replace(/^m in [^]*?\/help/, "header\n/help")
      .replace(/^m in .*/, "header"),
  );
  const head = "header\n/help\n› go\n";
  assert.deepEqual(copies, [
    "header",
    "  row01",
    "  row02",
    "  row04",
    "  row04",
    "  row09",
    "header",
    "header",
    "m i",
    head,
    head.slice(0, -4),
  ]);
});

test("Esc ends a search where the window was, Shift-Enter steps down", async (t) => {
  const l = await lab(t, [{ say: rows.join("\n\n") }]);
  settings(l, {});
  const r = await l.type([
    [PROMPT, "go\r"],
    ["tokens", ESC + "/row0"],
    [ESC + "[7mrow0", "\r"],
    [ESC + "[7mrow0", ESC + "[13;2u"],
    ["the one below", ESC],
    ["row60", "\x04"],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.match(r.out, /the one below[^]*row60/);
});

const opener = (l) => {
  const bin = join(l.root, "bin");
  mkdirSync(bin, { recursive: true });
  writeFileSync(join(bin, "xdg-open"), `#!/bin/sh\necho "$1" >> ${join(l.root, "opened")}\n`, {
    mode: 0o755,
  });
  return { PATH: `${bin}:${process.env.PATH}` };
};
const opened = (l) =>
  existsSync(join(l.root, "opened")) ? readFileSync(join(l.root, "opened"), "utf8") : "";

test("links are clickable, tagged by Alt-O, opened by a letter or a click", async (t) => {
  const l = await lab(t, [
    { say: "see [the docs](https://docs.example/a) and https://bare.example/b today" },
  ]);
  settings(l, {});
  const env = opener(l);
  const r = await l.type(
    [
      [PROMPT, "go\r"],
      ["tokens", ESC + "o"],
      ["[b]", "b"],
      ["opening https://bare.example/b", ESC + "o"],
      ["[a]", "a"],
      ["opening https://docs.example/a", mouse(0, 10, 5) + mouse(0, 10, 5, "m")],
      ["opening https://docs.example/a", "\x04"],
    ],
    env,
  );
  assert.equal(r.code, 0, r.err + r.out);
  assert.match(r.out, /\x1b\]8;;https:\/\/docs\.example\/a\x1b\\ *the/);
  assert.match(r.out, /\(https:\/\/docs\.example\/a\)/);
  assert.equal(
    opened(l),
    "https://bare.example/b\nhttps://docs.example/a\nhttps://docs.example/a\n",
  );
});

test("only web addresses reach the browser, and each is shown whole first", async (t) => {
  const long = `https://docs.example/${"a".repeat(200)}/end`;
  const l = await lab(t, [{ say: `see [local](file:///etc/passwd) and [docs](${long})` }]);
  settings(l, { screen: "inline", hyperlinks: "always" });
  const r = await l.type(
    [
      [PROMPT, "go\r"],
      ["tokens", "/links file:///etc/passwd\r"],
      ["only addresses of the web", "/links javascript:alert(1)\r"],
      ["only addresses of the web", "/links\r"],
      ["Open which link?", "1\r"],
      ["opening https://", "\x04"],
    ],
    opener(l),
  );
  assert.equal(r.code, 0, r.err + r.out);
  assert.equal(opened(l), `${long}\n`);
  assert.doesNotMatch(r.out, /\x1b\]8;;file:/);
  const listed = r.out.slice(r.out.indexOf("Open which link?"));
  assert.ok(listed.indexOf(long) < listed.indexOf("opening "), "whole, and before it opens");
});

test("showLinkUrl off hides an address only where the label leads there", async (t) => {
  const l = await lab(t, [{ say: "see [the docs](https://docs.example/a)" }]);
  settings(l, { screen: "inline", showLinkUrl: false, hyperlinks: "always" });
  const r = await l.type([
    [PROMPT, "go\r"],
    ["tokens", "\x04"],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.doesNotMatch(r.out, /\(https:/);
  assert.match(r.out, /\x1b\]8;;https:\/\/docs\.example\/a\x1b\\/);
});
