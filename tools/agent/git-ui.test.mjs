// omp's `git`: the changes on the whole screen, staged and committed from it.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, PTY } from "./chat-bench.mjs";

// The screen needs more room than a chat does.
const WIDE = PTY.replace('"HHHH",24,60', '"HHHH",40,140');

function lab(t) {
  const root = realpathSync(mkdtempSync(join(homedir(), ".agent-gitui-")));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const repo = join(root, "repo");
  mkdirSync(join(repo, "src"), { recursive: true });
  const env = {
    PATH: process.env.PATH,
    HOME: homedir(),
    TERM: "xterm",
    AGENT_CONFIG: join(root, "config"),
    AGENT_STATE: join(root, "state"),
  };
  const git = (...a) => execFileSync("git", a, { cwd: repo, env, encoding: "utf8" });
  git("init", "-q");
  git("config", "user.name", "T");
  git("config", "user.email", "t@example.com");
  const lines = Array.from({ length: 30 }, (_, k) => `line ${k + 1}`);
  writeFileSync(join(repo, "a.txt"), `${lines.join("\n")}\n`);
  git("add", "-A");
  git("commit", "-qm", "the first one");
  /** Runs `agent git`, typing each key when its word has been drawn. */
  const ui = (keys, words = []) =>
    new Promise((done) => {
      const typed = JSON.stringify(keys.map(([wait, key]) => [wait, key, 0.3]));
      const child = spawn("python3", ["-c", WIDE, typed, BIN, "git", ...words], { cwd: repo, env });
      let out = "";
      for (const s of [child.stdout, child.stderr])
        s.setEncoding("utf8").on("data", (x) => (out += x));
      child.on("close", (code) => done({ code, out }));
    });
  return { root, repo, git, ui, lines };
}

/** Two changes far apart, so that they are two hunks, and a new file. */
function change(l) {
  const next = [...l.lines];
  next[1] = "second CHANGED";
  next[27] = "near the end CHANGED";
  writeFileSync(join(l.repo, "a.txt"), `${next.join("\n")}\n`);
  writeFileSync(join(l.repo, "src/b.txt"), "new file\n");
}

test("git shows the changes, stages one hunk, and commits what is staged", async (t) => {
  const l = lab(t);
  change(l);
  const r = await l.ui([
    ["2 file changes", "v"],
    ["inline view", "v"],
    ["Stage Hunk", "\t"],
    ["s/u stage", "s"],
    ["Staged hunk", "c"],
    ["▎", "only the second line"],
    ["only the second line", "\r"],
    ["Committed: only the second line", "q"],
  ]);
  assert.equal(r.code, 0, r.out);
  assert.equal(l.git("log", "-1", "--format=%s"), "only the second line\n");
  const made = l.git("show", "--format=", "HEAD");
  assert.match(made, /\+second CHANGED/);
  assert.doesNotMatch(made, /near the end CHANGED|b\.txt/);
  assert.match(l.git("status", "--porcelain"), /^ M a\.txt\n\?\? src\//);
});

test("git stages and unstages whole files, lines alone, and discards on a second press", async (t) => {
  const l = lab(t);
  change(l);
  // Space stages the chosen file and again takes it back.
  let r = await l.ui([
    ["2 file changes", " "],
    ["Staged a.txt", "q"],
  ]);
  assert.equal(r.code, 0, r.out);
  assert.match(l.git("status", "--porcelain"), /^M  a\.txt/);
  r = await l.ui([
    ["Staged Files (1)", "]"],
    ["Staged  · split", " "],
    ["Unstaged a.txt", "q"],
  ]);
  assert.match(l.git("status", "--porcelain"), /^ M a\.txt/);
  // One line of a change alone: the removal stays behind, the new line goes in.
  r = await l.ui([
    ["2 file changes", "3"],
    ["inline view", "\t"],
    ["s/u stage", "\x1b[B"],
    ["▌", "\x1b[1;2B"],
    ["▌", "\x1b[A"],
    ["▌", "s"],
    ["Staged", "q"],
  ]);
  assert.equal(r.code, 0, r.out);
  assert.match(l.git("diff", "--cached"), /\+second CHANGED/);
  l.git("reset", "-q");
  r = await l.ui([
    ["2 file changes", "\x1b[3~"],
    ["Press Delete again", "\x1b[3~"],
    ["Discarded 1 file", "q"],
  ]);
  assert.equal(r.code, 0, r.out);
  assert.equal(readFileSync(join(l.repo, "a.txt"), "utf8"), `${l.lines.join("\n")}\n`);
});

test("git shows a commit, a tree of folders and its keys", async (t) => {
  const l = lab(t);
  let r = await l.ui(
    [
      ["1 files in", "?"],
      ["Keyboard shortcuts", "q"],
      ["line 1", "q"],
    ],
    ["HEAD"],
  );
  assert.equal(r.code, 0, r.out);
  assert.match(r.out, /the first one[^]*T <t@example\.com>[^]*authored[^]*parent:/);
  assert.match(r.out, /line 30/);
  change(l);
  r = await l.ui([
    ["2 file changes", "t"],
    ["src/", "q"],
  ]);
  assert.equal(r.code, 0, r.out);
  r = await l.ui([], ["-C", join(l.root, "none")]);
  assert.notEqual(r.code, 0);
  assert.match(r.out, /No such file or directory/);
});
