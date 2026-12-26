// The keys and filters of `/tree`, through a real terminal.

import test from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { lab } from "./chat-bench.mjs";

const PROMPT = "› ";
const ESC = String.fromCharCode(27);
const settle = (l, config, keys) => {
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(join(l.root, "config", "config.json"), JSON.stringify(config));
  if (keys) writeFileSync(join(l.root, "config", "keybindings.yml"), keys);
};
const two = (l, more) =>
  l.type([
    [PROMPT, "first question\r"],
    ["answer one", "second question\r", 0.8],
    ["answer two", "/tree\r", 0.8],
    ...more,
  ]);
const ANSWERS = [{ say: "answer one" }, { say: "answer two" }];

test("Ctrl-O and Alt with a letter change what /tree shows; treeFilterMode says how it opens", async (t) => {
  const l = await lab(t, ANSWERS);
  settle(l, { treeFilterMode: "user-only" });
  const r = await two(l, [
    ["showing you", "\x0f", 0.5],
    ["showing labels", "\x0f", 0.5],
    ["showing branches", ESC + "a", 0.5],
    ["showing all", ESC + "u", 0.5],
    ["showing you", ESC + "b", 0.5],
    ["showing branches", ESC, 0.5],
    ["", "\x04", 0.8],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
});

test("the tree has a row for each tool call, which Alt-T and treeFilterMode no-tools leave out", async (t) => {
  const call = { calls: [["bash", { command: "echo from-a-tool" }]] };
  const l = await lab(t, [call, ...ANSWERS]);
  settle(l, {});
  const r = await two(l, [
    ["showing all", ESC + "t", 0.5],
    ["showing no-tools", ESC, 0.5],
    ["", "\x04", 0.8],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  const [all, without] = r.out.split("showing no-tools");
  assert.match(all, /tool: bash[^\n]*from-a-tool/);
  assert.doesNotMatch(without, /tool: bash/);
});

test("Alt-Up moves to the place before, and Enter goes there", async (t) => {
  const l = await lab(t, ANSWERS);
  settle(l, { branch_summary: { enabled: true } });
  const r = await two(l, [
    ["showing all", ESC + "[1;3A", 0.4],
    ["", ESC + "[1;3A", 0.4],
    ["", ESC + "[1;3A", 0.4],
    ["", "\r", 0.4],
    ["And what you leave", "\r", 0.4],
    ["› first question", "\x15\x04", 0.8],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
});

test("a key of one's own jumps to the branch before", async (t) => {
  const l = await lab(t, [...ANSWERS, { say: "answer three" }]);
  settle(l, {}, "app.tree.previousBranch: alt+w\n");
  const r = await two(l, [
    ["showing all", ESC, 0.4],
    ["", "/back 2\r", 0.6],
    ["", "\x15third question\r", 0.8],
    ["answer three", "/tree\r", 0.8],
    ["showing branches", ESC + "w", 0.4],
    ["", "\r", 0.4],
    ["", ESC, 0.5],
    ["", "\x15\x04", 0.8],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
});

test("a key of one's own jumps to the branch after", async (t) => {
  const l = await lab(t, [...ANSWERS, { say: "answer three" }]);
  settle(l, {}, "app.tree.previousBranch: alt+w\napp.tree.nextBranch: alt+y\n");
  const r = await two(l, [
    ["showing all", ESC, 0.4],
    ["", "/back 2\r", 0.6],
    ["", "\x15third question\r", 0.8],
    ["answer three", "/tree\r", 0.8],
    ["showing branches", ESC + "w", 0.4],
    ["", ESC + "y", 0.4],
    ["", "\r", 0.4],
    ["you are there", "\x15\x04", 0.8],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
});
