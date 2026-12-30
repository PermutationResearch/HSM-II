// What the terminal offers around a chat: lists, colours, keys, a pager.
//   blood build -o agent && node --test panel.test.mjs
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, PTY, lab } from "./chat-bench.mjs";

/** A chat in a terminal, where `keys` are typed: [wait for, then type]. */
async function typed(l, keys, words = [], more = {}) {
  const args = ["-c", PTY, JSON.stringify(keys), BIN];
  const child = spawn(
    "python3",
    [...args, "chat", l.src, "--url", l.url, "--model", "m", ...words],
    {
      env: { ...l.env, ...more, TERM: "xterm" },
      cwd: l.src,
    },
  );
  let out = "";
  for (const s of [child.stdout, child.stderr]) s.setEncoding("utf8").on("data", (x) => (out += x));
  await once(child, "close");
  return out;
}

const git = (dir, ...a) => execFileSync("git", ["-C", dir, ...a], { encoding: "utf8" });
const settings = (l, value) => {
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(join(l.root, "config/config.json"), JSON.stringify(value));
};

test("a question of an earlier chat is found again, and the status line says where we are", async (t) => {
  const l = await lab(t, [{ say: "ONE" }, { say: "TWO" }]);
  await l.pipe("explain the parser\n");
  const out = await typed(l, [
    ["m · src", "\u0012"],
    ["Search what", "pars"],
    ["explain", "\r"],
    ["› explain the parser", "\r"],
    ["7 out", "\u0004"],
  ]);
  assert.match(l.asked[1].body.messages.at(-1).content, /explain the parser/, out);
  assert.match(out, /m · src · \w+/);
});

test("own keys, the full answer of a tool and the whole talk in a pager", async (t) => {
  const l = await lab(t, [{ calls: [["bash", { command: "seq 1 40" }]] }, { say: "DONE" }]);
  writeFileSync(join(l.root, "less"), '#!/bin/sh\nfor f; do :; done\necho "PAGER[$(cat "$f")]"\n', {
    mode: 0o755,
  });
  settings(l, { chat: { keys: { f5: "/scroll" } } });
  const path = `${l.root}:${process.env.PATH}`;
  const out = await typed(
    l,
    [
      ["m · src", "count\r"],
      ["14 out", "\u000f"],
      ["]", "\u001b[15~"],
      ["]", "/hotkeys\r"],
      ["f5", "\u0004"],
    ],
    [],
    { PATH: path },
  );
  assert.match(out, /PAGER\[[^]*seq 1 40[^]*\n40\]/);
  assert.match(out, /PAGER\[[^]*› count[^]*DONE/);
});

test("a setting is changed from the list, and a theme at once", async (t) => {
  const l = await lab(t, []);
  await typed(l, [
    ["m · src", "/settings\r"],
    ["Settings", "theme"],
    ["› theme", "\r"],
    ["chat.theme", "colour"],
    ["› colour-blind", "\r"],
    ["colour-blind", "\u001b"],
    ["m · src", "/nothing\r"],
    ["38;5;208m", "\u0004"],
  ]);
  assert.equal(
    JSON.parse(readFileSync(join(l.root, "config/config.json"), "utf8")).chat.theme,
    "colour-blind",
  );
});

test("a file is staged and committed from the list", async (t) => {
  const l = await lab(t, []);
  writeFileSync(join(l.src, "new.txt"), "x\n");
  git(l.src, "commit", "-qm", "first", "--allow-empty");
  const out = await typed(l, [
    ["m · src", "/git\r"],
    ["?? new.txt", "\u001b[B"],
    ["› ?? new.txt", " "],
    ["› A new.txt", "c"],
    ["message", "add new\r"],
    ["add new", "\u0004"],
  ]);
  assert.equal(
    git(l.src, "log", "-1", "--format=%s", "--name-only").trim(),
    "add new\n\nnew.txt",
    out,
  );
});

test("files are offered by the letters in them, and vim's keys edit", async (t) => {
  const l = await lab(t, [{ say: "ok" }]);
  mkdirSync(join(l.src, "deep/er"), { recursive: true });
  writeFileSync(join(l.src, "deep/er/wanted.txt"), "HERE\n");
  settings(l, { chat: { vim: true } });
  const out = await typed(l, [
    ["m · src", "read @wntd"],
    ["deep/er/wanted.txt", "\t"],
    ["› @deep", "\u001b"],
    ["NORMAL", "0cwsee"],
    ["see", "\r"],
    ["7 out", "\u0004"],
  ]);
  assert.match(l.asked[0].body.messages.at(-1).content, /see @deep\/er\/wanted.txt[^]*HERE/, out);
});
