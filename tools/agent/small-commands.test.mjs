// What omp's small commands do besides what start.test.mjs already shows:
// shells, gc, session, render, worktree, omp:// and the predictions of stats.
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  utimesSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { test } from "node:test";

import { BIN, lab } from "./chat-bench.mjs";

const run = (l, args, more = {}) =>
  spawnSync(BIN, args, { cwd: l.src, encoding: "utf8", env: { ...l.env, ...more } });
const json = (file, value) => writeFileSync(file, JSON.stringify(value));
const script = (file, text) => {
  writeFileSync(file, `#!/bin/sh\n${text}\n`);
  chmodSync(file, 0o755);
};

test("bash and sh pass over an old bash for a newer one, and zsh is the computer's", async (t) => {
  const l = await lab(t, []);
  const [old, young] = ["old", "young"].map((name) => join(l.root, name));
  for (const [folder, major] of [
    [old, 3],
    [young, 5],
  ]) {
    mkdirSync(folder);
    script(
      join(folder, "bash"),
      `case "$3" in 'echo $BASH_VERSINFO') echo ${major};; *) echo "bash ${major}: $*"; exit 4;; esac`,
    );
  }
  script(join(young, "zsh"), 'echo "zsh: $*"; exit 5');
  const PATH = `${old}:${young}:${process.env.PATH}`;
  const bash = run(l, ["bash", "-c", "x", "--flag"], { PATH });
  assert.equal(bash.stdout, "bash 5: -c x --flag\n", bash.stderr);
  assert.equal(bash.status, 4);
  assert.equal(run(l, ["sh", "-c", "x"], { PATH }).stdout, "bash 5: --posix -c x\n");
  const zsh = run(l, ["zsh", "--version", "a b"], { PATH });
  assert.equal(zsh.stdout, "zsh: --version a b\n", zsh.stderr);
  assert.equal(zsh.status, 5);
});

test("gc keeps omp's defaults, checkpoints databases and compresses", async (t) => {
  const l = await lab(t, []);
  const state = join(l.root, "state");
  const long_ago = new Date(Date.now() - 90 * 86_400_000);
  const chat = (name) => {
    const desk = join(state, name);
    mkdirSync(desk, { recursive: true });
    json(join(desk, "chat.json"), {
      root: l.src,
      network: "None",
      engine: "Local",
      model: "m",
      url: "",
    });
    utimesSync(join(desk, "chat.json"), long_ago, long_ago);
    utimesSync(desk, long_ago, long_ago);
  };
  // Ten of a folder are kept, so only the eleventh and twelfth are cold.
  for (let k = 10; k < 22; k++) chat(`chat-${k}`);
  const dry = run(l, ["gc", "--archive", "--retain-newest-global=0"]);
  assert.equal(dry.stdout.match(/^archive /gm)?.length, 2, dry.stdout + dry.stderr);
  // Leftovers go only when asked.
  mkdirSync(join(state, "chat-10"), { recursive: true });
  writeFileSync(join(state, "chat-10/open"), "999999");
  assert.equal(run(l, ["gc", "--apply"]).status, 0);
  assert.ok(existsSync(join(state, "chat-10/open")));
  assert.match(run(l, ["gc", "--stale", "--apply"]).stdout, /stale .*chat-10\/open/);
  assert.ok(!existsSync(join(state, "chat-10/open")));

  const banks = join(l.root, "config/memory/banks");
  mkdirSync(banks, { recursive: true });
  const db = join(banks, "one.db");
  // Copied while it is open, since a Mac's sqlite3 empties the log as it closes.
  const open = join(l.root, "open.db");
  execFileSync("sqlite3", [open], {
    input: `PRAGMA journal_mode=WAL;\ncreate table t(x);\ninsert into t values(1);\n.shell cp ${open} ${db} && cp ${open}-wal ${db}-wal\n`,
  });
  assert.ok(existsSync(`${db}-wal`));
  assert.match(run(l, ["gc", "--wal"]).stdout, /^wal {2}.*one\.db$/m);
  const before = readFileSync(`${db}-wal`).length;
  assert.ok(before > 0);
  const done = run(l, ["gc", "--wal", "--apply"]);
  assert.equal(done.status, 0, done.stderr);
  assert.equal(existsSync(`${db}-wal`) ? readFileSync(`${db}-wal`).length : 0, 0);
  assert.equal(run(l, ["gc", "--blobs", "--apply"]).status, 0);

  // The Mac's `ditto`, stood in for: it copies and leaves a mark.
  const ditto = join(l.root, "ditto");
  script(ditto, 'cp -Rp "$2" "$3" && : > "$3/packed"');
  const packed = run(l, ["gc", "--compress", "--apply"], { AGENT_DITTO: ditto });
  assert.match(packed.stdout, /compress {2}chat-11/, packed.stderr);
  assert.ok(existsSync(join(state, "chat-11/packed")));
});

test("omp:// reads the manual beside the program", async (t) => {
  const l = await lab(t, []);
  const list = run(l, ["read", "omp://"]);
  assert.equal(list.status, 0, list.stderr);
  assert.match(list.stdout, /omp:\/\/README\.md[^]*omp:\/\/saved-chats/);
  assert.match(run(l, ["read", "omp://saved-chats"]).stdout, /## Saved chats/);
  assert.match(run(l, ["read", "omp://README.md/:1-2"]).stdout, /^1\t/);
  assert.equal(run(l, ["read", "omp://nothing-of-the-kind"]).status, 2);
});

test("find --no-judge and --offline ask nobody", async (t) => {
  const l = await lab(t, []);
  for (const flag of ["--no-judge", "--offline"]) {
    const r = run(l, ["find", "greeting", flag]);
    assert.equal(r.status, 1, flag + r.stderr);
    assert.match(r.stderr, /nothing was judged/);
  }
  assert.equal(l.asked.length, 0);
});

test("session moved and lease, and import-claude --cwd", async (t) => {
  const l = await lab(t, [{ say: "one" }, { say: "two" }]);
  await l.pipe("hello\n");
  const state = join(l.root, "state");
  const [chat] = readdirSync(state).filter((n) => n.startsWith("chat-"));
  assert.deepEqual(JSON.parse(run(l, ["session", "lease", "--json", "--", chat, "x"]).stdout), {
    held: [],
    unknown: [],
  });
  assert.equal(run(l, ["session", "lease", chat]).stdout, `free  ${chat}\n`);
  writeFileSync(join(state, chat, "open"), `${process.pid}`);
  assert.deepEqual(JSON.parse(run(l, ["session", "lease", "--json", chat]).stdout).held, [chat]);
  assert.equal(run(l, ["session", "moved", chat, "--to", "cloud"]).status, 2);
  writeFileSync(join(state, chat, "open"), "");
  const moved = run(l, ["session", "moved", chat, "--to", "cloud"]);
  assert.match(moved.stdout, /went to cloud/, moved.stderr);
  const again = await l.pipe("more\n", "--resume", chat, "--url", l.url);
  assert.equal(again.code, 0, again.err);
  assert.equal(readdirSync(state).filter((n) => n.startsWith("chat-")).length, 2);
  assert.equal(
    readFileSync(join(state, chat, "turns.jsonl"), "utf8")
      .trim()
      .split("\n").length,
    1,
  );

  const claude = join(l.root, "claude.jsonl");
  writeFileSync(
    claude,
    `${JSON.stringify({ type: "user", cwd: "/gone", message: { content: "from there" } })}\n`,
  );
  const there = join(l.root, "there");
  mkdirSync(there);
  const got = run(l, ["session", "import-claude", claude, "--cwd", there]);
  assert.equal(got.status, 0, got.stderr);
  const kept = JSON.parse(
    readFileSync(join(state, got.stdout.split("\n")[0], "chat.json"), "utf8"),
  );
  assert.match(kept.root, /\/there$/);
});

test("render draws the chat at a width, times it, repaints and keeps quiet", async (t) => {
  const l = await lab(t, [
    { calls: [["read", { path: "greet.txt" }]] },
    { say: `**Bold** ${"alpha beta gamma delta ".repeat(3)}` },
  ]);
  await l.pipe("draw this\n");
  const wide = run(l, ["render", "--width", "200"]);
  assert.equal(wide.status, 0, wide.stderr);
  assert.match(wide.stdout, /draw this[^]*●[^\n]*read [^\n]*greet\.txt[^]*Bold/);
  assert.match(wide.stdout, /\x1b\[/);
  const plain = run(l, ["render", "-w", "30", "--plain"]).stdout;
  assert.doesNotMatch(plain, /\x1b/);
  assert.ok(plain.split("\n").length > wide.stdout.split("\n").length);
  const timed = run(l, ["render", "-q", "-t", "--repaint", "2", "--height=40"]);
  assert.equal(timed.stdout, "");
  assert.match(timed.stderr, /load .* ms, draw .* ms, write .* ms, \d+ bytes, 80x40\n/);
  assert.equal(timed.stderr.match(/^repaint \d: /gm)?.length, 2);
  assert.equal(run(l, ["render", "--width", "wide"]).status, 2);
});

test("worktree lists and clears the Git worktrees we made", async (t) => {
  const l = await lab(t, []);
  const git = (...a) =>
    execFileSync("git", ["-c", "user.name=a", "-c", "user.email=a@b", ...a], {
      cwd: l.src,
      stdio: "pipe",
    });
  git("commit", "-q", "--allow-empty", "-m", "x");
  const made = join(l.src, ".agent/worktrees");
  git("worktree", "add", "-q", "-b", "pr-1", join(made, "pr-1"));
  git("worktree", "add", "-q", "-b", "pr-2", join(made, "pr-2"));
  writeFileSync(join(made, "pr-2/new.txt"), "kept\n");
  const base = join(l.root, "base");
  git("worktree", "add", "-q", "-b", "far", join(base, "far"));
  mkdirSync(join(l.root, "config"), { recursive: true });
  json(join(l.root, "config/config.json"), { worktree: { base } });
  const stand = join(l.root, "checkout.sh");
  script(stand, "echo '[]'");
  const env = { CHECKOUT_BIN: stand };
  const list = run(l, ["worktree", "list", "--json"], env);
  assert.equal(list.status, 0, list.stderr);
  const trees = JSON.parse(list.stdout).git;
  assert.deepEqual(trees.map((x) => [x.branch, x.state]).sort(), [
    ["far", "clean"],
    ["pr-1", "clean"],
    ["pr-2", "has changes"],
  ]);
  const dry = run(l, ["worktree", "clear", "-n"], env);
  assert.match(dry.stdout, /pr-1 {2}pr-1 {2}would be removed/);
  assert.ok(existsSync(join(made, "pr-1")));
  const clear = run(l, ["worktree", "clear"], env);
  assert.match(clear.stdout, /pr-2 {2}kept: it has changes/);
  assert.match(clear.stdout, /pr-1 {2}pr-1 {2}removed/);
  assert.ok(!existsSync(join(made, "pr-1")) && !existsSync(join(base, "far")));
  assert.ok(existsSync(join(made, "pr-2/new.txt")));
  assert.match(run(l, ["worktree", "clear", "--all"], env).stdout, /pr-2 {2}removed/);
  assert.ok(!existsSync(join(made, "pr-2")));
});

test("stats --predictions counts which predicted message was sent", async (t) => {
  const l = await lab(t, [
    { say: "It is fixed." },
    { say: "run the tests\nshow the diff" },
    { say: "ran" },
  ]);
  mkdirSync(join(l.root, "config"), { recursive: true });
  json(join(l.root, "config/config.json"), {
    composer: { predictions: true, predictionAlternatives: true },
  });
  const r = await l.type([
    ["› ", "fix it\r"],
    ["run the tests", "\t"],
    ["run the tests", "\r", 0.5],
    ["ran", "\x04", 0.8],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  const out = run(l, ["stats", "--predictions", "-j"]);
  assert.deepEqual(JSON.parse(out.stdout), { shown: 1, accepted: 1, by_alternative: [1, 0, 0, 0] });
  assert.match(run(l, ["stats", "--predictions"]).stdout, /^1 of 1 accepted \(100%\)/);
});
