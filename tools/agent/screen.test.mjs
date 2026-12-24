// How the screen and its keys follow the settings.
import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { lab } from "./chat-bench.mjs";

const settings = (l, value, keys) => {
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(join(l.root, "config", "config.json"), JSON.stringify(value));
  if (keys) writeFileSync(join(l.root, "config", "keybindings.yml"), keys);
};
const said = (l, n = 0) => l.asked[n].body.messages.at(-1).content;

test("confirmClear and confirmExit want a second press, and cleared text comes back", async (t) => {
  const l = await lab(t, [{ say: "ok" }]);
  settings(l, { input: { confirmClear: "double", confirmExit: "double" } });
  const r = await l.type([
    ["› ", "keep me\x03"],
    ["Ctrl-C again clears", "\x03"],
    ["› ", "\x1b[A\r"],
    ["ok", "\x04"],
    ["again leaves", "\x04"],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.equal(said(l), "keep me");
});

test("exit before the first message leaves, without asking the model", async (t) => {
  const l = await lab(t, []);
  const r = await l.type([["› ", "Quit\r"]]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.equal(l.asked.length, 0);
});

test("a command's name alone runs it, and twice once there is talk", async (t) => {
  const l = await lab(t, [{ say: "answer" }]);
  settings(l, { input: { bareSlashCommands: true, continueShortcuts: ["c"] } });
  const r = await l.type([
    ["› ", "todo\r"],
    ["no list", "hi\r"],
    ["answer", "todo\r"],
    ["send it again", "\r"],
    ["no list", "c\r"],
    ["› ", "\x04"],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.equal(l.asked.length, 2);
  assert.match(said(l, 1), /Go on\./);
});

test("Escape twice on an empty line opens the tree", async (t) => {
  const l = await lab(t, [{ say: "answer" }]);
  settings(l, { doubleEscapeAction: "tree" });
  const r = await l.type([
    ["› ", "hi\r"],
    ["answer", "\x1b\x1b"],
    ["Go to", "\x1b"],
    ["› ", "\x04"],
  ]);
  assert.match(r.out, /Go to/, r.err + r.out);
});

test("keybindings.yml moves editing keys and commands, and says what it cannot", async (t) => {
  const l = await lab(t, [{ say: "ok" }]);
  settings(
    l,
    {},
    "tui.input.submit: Alt+S\ntui.editor.deleteToLineStart: [Alt+U]\napp.plan.toggle: Alt+Shift+P\napp.nothing: ctrl+x\napp.history.search: ctrl+shift+f\n",
  );
  const r = await l.type([
    ["› ", "\x1bP"],
    ["plan mode", "junk\x15\x1bu"],
    ["› ", "one\r\x1bs"],
    ["ok", "\x04"],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.equal(l.asked.length, 1);
  assert.match(said(l), /one$/);
  assert.doesNotMatch(said(l), /junk/);
  assert.match(r.out, /app\.nothing: there is no such action/);
  assert.match(r.out, /cannot tell ctrl\+shift\+f apart/);
});
