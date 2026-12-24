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
      ["opened https://bare.example/b", ESC + "o"],
      ["[a]", "a"],
      ["opened https://docs.example/a", mouse(0, 10, 5) + mouse(0, 10, 5, "m")],
      ["opened https://docs.example/a", "\x04"],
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
