// omp's `git`: the changes on the whole screen, staged and committed from it.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { crc32, deflateSync } from "node:zlib";
import { BIN, lab as server, PTY } from "./chat-bench.mjs";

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
  const ui = (keys, words = [], more = {}) =>
    new Promise((done) => {
      const typed = JSON.stringify(keys.map(([wait, key]) => [wait, key, 0.3]));
      const child = spawn("python3", ["-c", WIDE, typed, BIN, "git", ...words], {
        cwd: repo,
        env: { ...env, ...more },
      });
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
    ["src/b.txt  +1", "]"],
    ["a.txt  +2", "v"],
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
    ["src/b.txt  +1", "]"],
    ["a.txt  +2", " "],
    ["Staged a.txt", "q"],
  ]);
  assert.equal(r.code, 0, r.out);
  assert.match(l.git("status", "--porcelain"), /^M  a\.txt/);
  r = await l.ui([
    ["src/b.txt  +1", "]"],
    ["Staged  · split", " "],
    ["Unstaged a.txt", "q"],
  ]);
  assert.match(l.git("status", "--porcelain"), /^ M a\.txt/);
  // One line of a change alone: the removal stays behind, the new line goes in.
  r = await l.ui([
    ["src/b.txt  +1", "]"],
    ["a.txt  +2", "3"],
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
  l.git("add", "a.txt");
  r = await l.ui([
    ["src/b.txt  +1", "]"],
    ["a.txt  +2", "\x1b[3~"],
    ["Discard changes to a.txt? Press", "\x1b[3~"],
    ["Discarded a.txt", "q"],
  ]);
  assert.equal(l.git("status", "--porcelain"), "?? src/\n");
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
  // Folders first, as a tree; `t` gives the paths and keeps the file.
  r = await l.ui([
    ["▾ src/", "t"],
    ["? src/b.txt", "q"],
  ]);
  assert.equal(r.code, 0, r.out);
  r = await l.ui([], ["-C", join(l.root, "none")]);
  assert.notEqual(r.code, 0);
  assert.match(r.out, /No such file or directory/);
});

/** A click of the left button at a column and a row, counted from one. */
const click = (col, row) => `\x1b[<0;${col};${row}M`;

test("the mouse stages all, amends and commits", async (t) => {
  const l = lab(t);
  change(l);
  // The list is 40 columns wide at the right of 140; its heading is on row 6.
  const r = await l.ui([
    ["2 file changes", click(132, 6)],
    ["Staged 2 files", click(105, 35)],
    ["☑", click(105, 37)],
    ["▎", "said again"],
    ["said again", click(105, 40)],
    ["Committed: said again", "q"],
  ]);
  assert.equal(r.code, 0, r.out);
  assert.equal(l.git("log", "--format=%s"), "said again\n");
  assert.match(l.git("show", "--format=", "HEAD"), /near the end CHANGED/);
  assert.equal(l.git("status", "--porcelain"), "");
});

test("a hunk is discarded on the second x; whitespace can be ignored and lines wrapped", async (t) => {
  const l = lab(t);
  change(l);
  let r = await l.ui([
    ["src/b.txt  +1", "]"],
    ["a.txt  +2", "4"],
    ["hunk view", "\t"],
    ["s/u stage", "x"],
    ["Press x again", "x"],
    ["Discarded hunk", "q"],
  ]);
  assert.equal(r.code, 0, r.out);
  const text = readFileSync(join(l.repo, "a.txt"), "utf8");
  assert.match(text, /^line 2$/m);
  assert.match(text, /near the end CHANGED/);
  l.git("checkout", "-q", "a.txt");
  rmSync(join(l.repo, "src/b.txt"));
  const long = `def f(x):\n    return "${"a".repeat(120)}TAIL"  # why\n`;
  writeFileSync(join(l.repo, "m.py"), long);
  l.git("add", "m.py");
  l.git("commit", "-qm", "code");
  writeFileSync(join(l.repo, "m.py"), long.replace("    return", "        return"));
  r = await l.ui([
    ["1 file changes", "w"],
    ["wrapped", "b"],
    ["Ignoring whitespace-only", "q"],
  ]);
  assert.equal(r.code, 0, r.out);
  // Code is in its colours, and the end of a long line shows once it wraps.
  assert.ok(r.out.includes("\x1b[34mdef\x1b[39m"), "a word of the language is blue");
  assert.match(r.out, /wrapped[^]*TAIL/);
});

test("a picture that changed is told before and after, and drawn where that can be", async (t) => {
  const l = lab(t);
  const png = (w, h) => {
    const chunk = (type, data) => {
      const body = Buffer.concat([Buffer.from(type), data]);
      const out = Buffer.alloc(body.length + 8);
      out.writeUInt32BE(data.length, 0);
      body.copy(out, 4);
      out.writeUInt32BE(crc32(body), body.length + 4);
      return out;
    };
    const head = Buffer.alloc(13);
    head.writeUInt32BE(w, 0);
    head.writeUInt32BE(h, 4);
    head.set([8, 2, 0, 0, 0], 8);
    const sign = Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]);
    const pixels = deflateSync(Buffer.alloc((w * 3 + 1) * h));
    const parts = [chunk("IHDR", head), chunk("IDAT", pixels), chunk("IEND", Buffer.alloc(0))];
    return Buffer.concat([sign, ...parts]);
  };
  writeFileSync(join(l.repo, "i.png"), png(20, 10));
  l.git("add", "i.png");
  l.git("commit", "-qm", "picture");
  writeFileSync(join(l.repo, "i.png"), png(30, 20));
  const r = await l.ui([["After · PNG", "q"]], [], { TERM_PROGRAM: "iTerm.app" });
  assert.equal(r.code, 0, r.out);
  assert.match(r.out, /\[Image: i\.png \[image\/png\] 20x10\]/);
  assert.match(r.out, /\[Image: i\.png \[image\/png\] 30x20\]/);
  assert.ok(r.out.includes("\x1b]1337;File=inline=1;width="), "the picture is drawn");
});

test("a model writes the message, and stages what it is asked to", async (t) => {
  const model = await server(t, [
    { say: '{"stage":[1]}' },
    { say: "Change the end\n\nOnly the end." },
  ]);
  const l = lab(t);
  change(l);
  mkdirSync(join(l.root, "config"));
  writeFileSync(
    join(l.root, "config/config.json"),
    JSON.stringify({ chat: { url: model.url, model: "m" } }),
  );
  const r = await l.ui(
    [
      ["2 file changes", click(140, 6)],
      ["▎", "the end of the file"],
      ["the end of the file", "\r"],
      ["Staged 1 change", "c"],
      ["▎", "\r"],
      ["Message written", "\r"],
      ["Committed: Change the end", "q"],
    ],
    [],
    { AGENT_API_KEY: "k-1" },
  );
  assert.equal(r.code, 0, r.out);
  assert.match(JSON.stringify(model.asked[0].body), /Stage: the end of the file/);
  const made = l.git("show", "--format=%B", "HEAD");
  assert.match(made, /^Change the end\n\nOnly the end\./);
  assert.match(made, /\+near the end CHANGED/);
  assert.doesNotMatch(made, /second CHANGED|b\.txt/);
});

test("symbolPreset ascii draws the git screen's marks in ascii", async (t) => {
  const l = lab(t);
  change(l);
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(join(l.root, "config", "config.json"), '{"chat":{"symbolPreset":"ascii"}}');
  const r = await l.ui([["src/b.txt  +1", "q"]]);
  assert.equal(r.code, 0, r.out);
  assert.doesNotMatch(r.out, /[✕─│▎▶▾▸]/);
});
