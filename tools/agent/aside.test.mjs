// `/btw` steers and folding, queued follow-ups, the live token rate, the chat's
// own files and a chat's forks, through a real terminal.

import test from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { lab } from "./chat-bench.mjs";

const PROMPT = "› ";
const ESC = String.fromCharCode(27);
const CTRL_ENTER = ESC + "[13;5u";
const said = (l) => l.asked.map((a) => a.body.messages.at(-1).content);
const config = (l, value) => {
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(join(l.root, "config", "config.json"), JSON.stringify(value));
};

test("a /btw answer drafts a steer, which Alt-I sends; fullscreen folds it by Alt-S", async (t) => {
  const answer = "Spaces are used.\n\n<inject>please use tabs</inject>";
  const l = await lab(t, [{ say: answer }, { say: "tabs then" }]);
  config(l, { tui: { screen: "fullscreen" } });
  const r = await l.type([
    [PROMPT, "/btw tabs or spaces?\r"],
    ["Alt-I sends", ESC + "s", 0.8],
    ["folded", ESC + "s", 0.5],
    ["Spaces are used", ESC + "i", 0.5],
    ["tabs then", "\x04", 0.8],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.match(l.asked[0].body.messages.at(-1).content, /<inject>/);
  assert.equal(said(l)[1].includes("please use tabs"), true);
  assert.doesNotMatch(r.out, /<inject>please/);
});

test("outside the full screen Alt-S folds the latest /btw answer, and unfolds it", async (t) => {
  const l = await lab(t, [{ say: "tabs, always" }]);
  const r = await l.type([
    [PROMPT, "/btw tabs or spaces?\r"],
    ["tabs, always", "\u001bs", 0.8],
    ["folded", "\u001bs", 0.8],
    ["", "\x04", 1],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.match(r.out, /tabs, always[^]*\/btw tabs or spaces\?: folded[^]*tabs, always/);
});

test("with btw.inject off a side answer is asked for no steer", async (t) => {
  const l = await lab(t, [{ say: "Spaces." }]);
  config(l, { btw: { inject: false } });
  const r = await l.type([
    [PROMPT, "/btw tabs or spaces?\r"],
    ["Spaces.", "\x04", 0.8],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.doesNotMatch(l.asked[0].body.messages.at(-1).content, /<inject>/);
});

test("Alt-Up takes back the last follow-up that waits, whatever was typed since", async (t) => {
  const l = await lab(t, [{ say: "started ", later: ["done"], wait: 2500 }]);
  // Keep the PTY trigger contiguous while the answer is still in flight.
  config(l, { display: { shimmer: "disabled" } });
  const r = await l.type([
    [PROMPT, "go\r"],
    ["Ctrl-C stops", "first" + CTRL_ENTER + "second" + CTRL_ENTER],
    ["", "more" + ESC + "[1;3A", 0.4],
    ["done", "!\r", 1],
    ["tokens", "\x04", 1],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.deepEqual(said(l), ["go", "first", "second\nmore!"]);
});

test("composer.tokenRate tells the rate under an answer as it streams", async (t) => {
  const l = await lab(t, [{ say: "row one\n\n", later: ["row two\n\n", "end"], wait: 1500 }]);
  config(l, { composer: { tokenRate: true } });
  const r = await l.type([
    [PROMPT, "go\r"],
    ["tokens", "\x04", 0.8],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  const between = r.out.slice(r.out.indexOf("row one"), r.out.indexOf("row two"));
  assert.match(between, /\d+ tok\/s · Ctrl-C stops/);
  assert.match(r.out, /row two[^]*end/);
});

test("Alt-G opens a file the chat keeps in the editor", async (t) => {
  const l = await lab(t, []);
  config(l, { paste: { autoFileThreshold: 2 } });
  const editor = join(l.root, "editor");
  writeFileSync(editor, `#!/bin/sh\ncat "$1" > ${join(l.root, "edited")}\n`, { mode: 0o755 });
  const r = await l.type(
    [
      [PROMPT, ESC + "[200~one\rtwo\rthree\rfour" + ESC + "[201~"],
      ["paste-", "\x15" + ESC + "g", 0.5],
      ["Edit which file", "\r", 0.5],
      ["", "\x04", 1],
    ],
    { EDITOR: editor, VISUAL: "" },
  );
  assert.equal(r.code, 0, r.err + r.out);
  assert.match(readFileSync(join(l.root, "edited"), "utf8"), /one\ntwo\nthree\nfour/);
});

test("Alt-E shows a chat's forks under it", async (t) => {
  const l = await lab(t, [{ say: "base answer" }]);
  const r = await l.type([
    [PROMPT, "base question\r"],
    ["base answer", "/fork\r", 0.8],
    ["", "/resume\r", 0.8],
    ["Go to ·", ESC + "e", 0.5],
    ["↳", ESC, 0.5],
    ["", "\x04", 0.8],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
});

test("local:// is the chat's own folder: written, read, and listed by /local", async (t) => {
  const l = await lab(t, [
    { calls: [["write", { path: "local://note.md", content: "kept aside\n" }]] },
    { calls: [["read", { path: "local://note.md" }]] },
    { say: "done" },
  ]);
  const r = await l.pipe("go\n/local\n", "--yolo");
  assert.equal(r.code, 0, r.err + r.out);
  const told = l.asked[2].body.messages.filter((m) => m.role === "tool").map((m) => m.content);
  assert.match(told[0], /wrote local:\/\/note\.md/);
  assert.match(told[1], /kept aside/);
});
