// What is used every day: settings, finding one's way back, completion, colour,
// searching, removing and applying.
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, utimesSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, lab, mountTable } from "./lab.mjs";

/** A lab whose output is coloured as the test asks. */
function homed(t, files) {
  const l = lab(t, files);
  delete l.env.NO_COLOR;
  return l;
}

test("config reads and writes the settings and the rules", (t) => {
  const l = homed(t, { a: "1\n" });
  l.ok("config", "set", "stale_purge", "2h");
  assert.equal(l.ok("config", "get", "stale_purge"), "2h");
  assert.match(readFileSync(join(l.home, ".config/checkouts/settings"), "utf8"), /stale_purge/);
  // A key the settings do not know would break every later command.
  l.ok("ls");
  assert.match(l.ok("config", "list"), /stale_purge/);
  l.ok("config", "set", "rules", "local *.log");
  assert.match(readFileSync(join(l.src, ".o2/ovnfs.yml"), "utf8"), /local \*\.log/);
  l.ok("new", ".", "--name", "c");
  l.edit("x.log", "kept here\n");
  assert.equal(JSON.parse(l.ok("--json", "explain", "c", "x.log")).class, "local");
  l.ok("config", "set", "--global", "rules", "local *.tmp");
  assert.equal(JSON.parse(l.ok("--json", "explain", "c", "y.tmp")).class, "local");
  l.ok("config", "unset", "stale_purge");
  assert.equal(l.run("config", "get", "stale_purge").status, 1);
  assert.equal(l.run("config", "unset", "stale_purge").status, 5);
  assert.equal(l.run("config", "set", "nonsense", "1").status, 2);
  l.env.EDITOR = 'sh -c \'echo "  local *.bak" >> "$0"\'';
  delete l.env.VISUAL;
  l.ok("config", "edit");
  assert.equal(JSON.parse(l.ok("--json", "explain", ".", "z.bak")).class, "local");
});

test("source, completion and colour", (t) => {
  const l = homed(t, { "d/a": "1\n" });
  l.ok("new", ".", "--name", "c");
  assert.equal(l.ok("source", "c"), l.src);
  const inside = spawnSync(BIN, ["source"], {
    cwd: join(l.work, "d"),
    env: l.env,
    encoding: "utf8",
  });
  assert.equal(inside.stdout.trim(), l.src);
  assert.equal(l.run("source").status, 1);
  const script = l.ok("completion", "bash");
  l.put(
    "../done.sh",
    `${script}\nCOMP_WORDS=("${BIN}" rm ""); COMP_CWORD=2; _checkout; echo "\${COMPREPLY[@]}"\nCOMP_WORDS=("${BIN}" di); COMP_CWORD=1; _checkout; echo "\${COMPREPLY[@]}"\n`,
  );
  const done = execFileSync("bash", [join(l.root, "done.sh")], { env: l.env, encoding: "utf8" });
  assert.equal(done.trim(), "c\ndiff");
  assert.ok(l.ok("completion", "zsh").startsWith("#compdef checkout"));
  assert.match(l.ok("completion", "fish"), /complete -c checkout/);
  l.edit("d/a", "2\n");
  assert.equal(l.ok("diff", "c"), "M\td/a");
  assert.match(l.ok("--color", "always", "diff", "c"), /\x1b\[33mM\x1b\[0m\td\/a/);
  assert.match(l.ok("--color", "always", "diff", "c", "-p"), /\x1b\[32m\+/);
  assert.match(l.ok("--color", "always", "--help"), /\x1b\[36m/);
  assert.match(l.ok("--color", "always", "help", "rm"), /\x1b\[1m/);
  l.env.CLICOLOR_FORCE = "1";
  assert.match(l.ok("ls"), /\x1b\[/);
  l.env.NO_COLOR = "1";
  assert.ok(!l.ok("ls").includes("\x1b"));
  assert.equal(l.run("--color", "sometimes", "ls").status, 2);
});

test("diff can count lines, name paths only, and keep to some paths", (t) => {
  const l = homed(t, { "d/a": "1\n2\n", b: "1\n", bin: "x\0y" });
  l.ok("new", ".", "--name", "c");
  l.edit("d/a", "1\n3\n4\n");
  l.edit("b", "2\n");
  l.edit("bin", "x\0z");
  const stat = l.run("diff", "c", "--stat");
  assert.equal(stat.stdout.trim(), "M\tb\t+1 -1\nM\tbin\tbinary\nM\td/a\t+2 -1");
  assert.match(stat.stderr, /3 path\(s\) changed, \+3 -2/);
  assert.equal(l.ok("diff", "c", "--name-only"), "b\nbin\nd/a");
  assert.equal(l.ok("diff", "c", "--name-only", "--", "d"), "d/a");
  assert.match(l.ok("diff", "c", "-p", "--", "b"), /^\+2$/m);
  assert.ok(!l.ok("diff", "c", "-p", "--", "b").includes("d/a"));
  assert.match(l.run("diff", "c", "--", "nope").stderr, /3 changed elsewhere/);
  l.ok("snap", "c");
  l.edit("b", "3\n");
  assert.equal(l.ok("diff", "c", "1", "--name-only"), "b");
  assert.equal(l.run("diff", "c", "d").status, 2);
  assert.equal(l.run("diff", "c", "--name-only", "-p").status, 2);
});

test("grep and glob take the options of ovnfs", (t) => {
  const l = homed(t, {
    "src/a.rs": "one\nNeedle two\nthree\nneedle four\n",
    "src/b.ts": "needle\n",
    "docs/c.md": "needle\n",
    ".hidden/d": "needle\n",
    "node_modules/m/e.js": "needle\n",
    ".gitignore": "ignored\n",
  });
  l.put("ignored/f", "needle\n");
  const found = (...a) =>
    l
      .run("grep", ...a)
      .stdout.trim()
      .split("\n")
      .filter(Boolean);
  const files = (...a) => found("needle", "-i", "--mode", "filesWithMatches", ...a);
  assert.deepEqual(files(), ["docs/c.md", "src/a.rs", "src/b.ts"]);
  assert.deepEqual(files("--hidden"), [".hidden/d", "docs/c.md", "src/a.rs", "src/b.ts"]);
  assert.deepEqual(files("--node-modules"), [
    "docs/c.md",
    "node_modules/m/e.js",
    "src/a.rs",
    "src/b.ts",
  ]);
  assert.ok(files("--no-ignore").includes("ignored/f"));
  assert.deepEqual(files("--type", "rust"), ["src/a.rs"]);
  assert.deepEqual(files("--exclude", "src"), ["docs/c.md"]);
  assert.deepEqual(files("--path", "src"), ["src/a.rs", "src/b.ts"]);
  assert.deepEqual(files("--max-depth", "1"), []);
  assert.deepEqual(files("--glob", "*.{ts,md}"), ["docs/c.md", "src/b.ts"]);
  assert.deepEqual(files("--glob", "*.ts", "--anchored"), []);
  assert.deepEqual(found("needle", "-i", "--mode", "count", "--path", "src"), [
    "src/a.rs:2",
    "src/b.ts:1",
  ]);
  assert.deepEqual(found("needle", "-i", "--max-count", "2"), [
    "docs/c.md:1:needle",
    "src/a.rs:2:Needle two",
  ]);
  assert.deepEqual(found("needle", "-i", "--offset", "3"), ["src/b.ts:1:needle"]);
  assert.deepEqual(found("needle", "-i", "--max-count-per-file", "1", "--glob", "*.rs"), [
    "src/a.rs:2:Needle two",
  ]);
  assert.deepEqual(found("Needle", "-B", "1", "-C", "5"), [
    "src/a.rs-1-one",
    "src/a.rs:2:Needle two",
  ]);
  assert.deepEqual(found("needle", "--max-file-size", "8", "--glob", "*.rs"), []);
  assert.deepEqual(found("needle two", "-i", "--max-columns", "6", "--literal"), [
    "src/a.rs:2:Needle",
  ]);
  assert.deepEqual(found("two\\nthree", "--multiline"), [
    "src/a.rs:2:Needle two",
    "src/a.rs:3:three",
  ]);
  assert.deepEqual(found("two\nthree", "--multiline", "-F"), [
    "src/a.rs:2:Needle two",
    "src/a.rs:3:three",
  ]);
  assert.equal(l.run("grep", "x", "--mode", "nope").status, 2);
  const list = (...a) => l.ok("glob", ...a).split("\n");
  assert.deepEqual(list("s*"), ["src/"]);
  assert.deepEqual(list("**/*.{md,ts}"), ["docs/c.md", "src/b.ts"]);
  assert.ok(list("**", "--hidden").includes(".hidden/d"));
  assert.ok(list("**", "--hidden", "--git-markers").includes(".git/"));
  assert.ok(list("**", "--no-ignore").includes("ignored/f"));
  assert.deepEqual(list("*", "--path", "src"), ["src/", "src/a.rs", "src/b.ts"]);
});

test("rm and drop look at what they are asked to", (t) => {
  const l = homed(t, { a: "1\n" });
  l.env.PI_SESSION_ID = "s-77";
  l.ok("new", ".", "--name", "c");
  delete l.env.PI_SESSION_ID;
  assert.match(l.ok("ls"), /session s-77/);
  const [first] = JSON.parse(l.ok("--json", "ls")).checkouts;
  assert.equal(first.session, "s-77");
  assert.match(first.touched, /\.\d{9}Z$/);
  l.edit("a", "2\n");
  assert.match(l.run("rm", "c", "--if-touched", first.touched).stderr, /has changed since/);
  assert.match(l.run("rm", "c", "--force", "--if-id", "other").stderr, /made again/);
  const [now] = JSON.parse(l.ok("--json", "ls")).checkouts;
  assert.equal(l.run("rm", "c").status, 1, "unapplied work is kept");
  // As ovnfs has it, changed files do not count; only commits do.
  l.ok("rm", "c", "--commits-only", "--if-id", now.id, "--if-touched", now.touched);
  l.ok("new", ".", "--name", "c");
  execFileSync(
    "git",
    ["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qam", "w", "--allow-empty"],
    { cwd: l.work },
  );
  l.ok("config", "set", "rm_guard", "commits");
  assert.match(l.run("rm", "c").stderr, /1 commit\(s\) that nothing else keeps/);
  l.ok("rm", "c", "--force");

  l.ok("new", ".", "--name", "p");
  l.ok("snap", "p", "-m", "one");
  l.ok("new", "--from", "1", "--name", "q");
  assert.match(l.run("drop", "1", "--if-unused").stderr, /in use by p, q/);
  const snaps = JSON.parse(l.ok("--json", "ls", "p")).snapshots;
  assert.deepEqual(snaps[0].dependent_checkouts, ["p", "q"]);
  l.ok("rm", "q");
  l.ok("rm", "p", "--drop-snapshots");
  assert.equal(l.run("drop", "1").status, 1, "released with the checkout");
  l.ok("new", ".", "--name", "p");
  l.ok("snap", "p");
  l.ok("config", "set", "sticky_snapshots", "false");
  l.ok("rm", "p", "--sticky-snapshots");
  l.ok("drop", "2", "--if-unused");
});

test("new --base opens what a checkout started from", (t) => {
  const l = homed(t, { a: "1\n" });
  l.ok("new", ".", "--name", "c");
  l.edit("a", "2\n");
  l.put("a", "3\n");
  l.ok("new", "--base", "c", "--name", "b");
  assert.equal(readFileSync(join(l.root, "work/b/a"), "utf8"), "1\n");
  assert.equal(l.ok("diff", "b"), "");
  const id = JSON.parse(l.ok("--json", "ls")).checkouts.find((c) => c.name === "c").base;
  l.ok("rm", "b");
  l.ok("new", "--base", id, "--name", "b");
  assert.equal(readFileSync(join(l.root, "work/b/a"), "utf8"), "1\n");
  assert.equal(l.run("new", "--base", "nope").status, 1);
  assert.equal(l.run("new", "--base", "c", "--from", "1").status, 1);
});

test("apply writes what merges and marks the rest in the folder", (t) => {
  const l = homed(t, { a: "1\n", b: "1\n", bin: "x\0" });
  l.ok("config", "set", "apply", "merge");
  l.ok("new", ".", "--name", "c");
  l.edit("a", "mine\n");
  l.edit("b", "2\n");
  l.edit("bin", "y\0");
  l.put("a", "theirs\n");
  l.put("bin", "z\0");
  const first = l.run("apply", "c");
  assert.equal(first.status, 1);
  assert.match(first.stdout, /M\tb\nboth sides changed a\nboth sides changed bin/);
  assert.match(l.has("a"), /^<<<<<<< folder\ntheirs\n=======\nmine\n>>>>>>> checkout c\n$/);
  assert.equal(l.has("b"), "2\n");
  assert.equal(l.has("bin"), "z\0", "what cannot be marked is left as it is");
  // The marked file waits until its markers are gone.
  assert.match(l.run("apply", "c").stdout, /both sides changed a/);
  l.put("a", "settled\n");
  l.put("bin", "x\0");
  l.ok("apply", "c");
  assert.equal(l.has("a"), "settled\n");
  assert.equal(l.has("bin"), "y\0");
});

test("default apply keeps mixed conflicts and clean changes out of the source", (t) => {
  const l = homed(t, { a: "base\n", bin: "base\0", b: "keep\n" });
  l.ok("new", ".", "--name", "c");
  l.edit("a", "candidate\n");
  l.edit("bin", "candidate\0");
  l.edit("b", "changed\n");
  l.put("a", "concurrent\n");
  l.put("bin", "concurrent\0");
  const before = l.state();
  for (const flags of [["--dry-run"], []]) {
    const result = l.run("--json", "apply", "c", ...flags);
    assert.equal(result.status, 1);
    const data = JSON.parse(result.stdout);
    assert.deepEqual(data.applied, []);
    assert.deepEqual(data.marked, ["a"]);
    assert.deepEqual(data.clashing, ["bin"]);
    assert.deepEqual(l.state(), before);
    if (flags.length) assert.equal(readFileSync(join(l.work, "a"), "utf8"), "candidate\n");
  }
  assert.match(l.run("apply", "c", "--force").stderr, /conflict markers/);
  assert.deepEqual(l.state(), before);
  l.edit("a", "resolved\n");
  assert.equal(l.run("apply", "c").status, 1);
  assert.deepEqual(l.state(), before);
  l.put("bin", "base\0");
  l.ok("apply", "c");
  assert.equal(l.has("a"), "resolved\n");
  assert.equal(l.has("b"), "changed\n");
  assert.equal(l.has("bin"), "candidate\0");
});

test("atomic retry waits for unresolved source markers from merge mode", (t) => {
  const l = homed(t, { a: "base\n", b: "keep\n" });
  l.ok("config", "set", "apply", "merge");
  l.ok("new", ".", "--name", "c");
  l.edit("a", "candidate\n");
  l.put("a", "concurrent\n");
  assert.equal(l.run("apply", "c").status, 1);
  l.edit("b", "changed\n");
  const before = l.state();
  const retry = l.run("apply", "c", "--atomic");
  assert.equal(retry.status, 1);
  assert.deepEqual(l.state(), before);
  assert.ok(retry.stderr.includes(l.src));
  l.put("a", "resolved\n");
  l.ok("apply", "c", "--atomic");
  assert.equal(l.has("a"), "resolved\n");
  assert.equal(l.has("b"), "changed\n");
});

test("apply can be atomic by default", (t) => {
  const l = homed(t, { a: "1\n", b: "1\n" });
  l.ok("config", "set", "apply", "atomic");
  l.ok("new", ".", "--name", "c");
  l.edit("a", "mine\n");
  l.edit("b", "2\n");
  l.put("a", "theirs\n");
  assert.equal(l.run("apply", "c").status, 1);
  assert.equal(l.has("a"), "theirs\n");
  assert.equal(l.has("b"), "1\n");
});

test("an applied checkout is removed after a while, unless it changed", (t) => {
  const l = homed(t, { a: "1\n" });
  l.ok("config", "set", "stale_purge", "1s");
  for (const name of ["done", "again", "open"]) l.ok("new", ".", "--name", name);
  l.edit("done/a", "2\n");
  assert.match(l.run("apply", "done").stderr, /done is removed at /);
  const again = join(l.root, "work/again/b");
  writeFileSync(again, "new\n");
  l.ok("apply", "again");
  writeFileSync(again, "newer\n");
  execFileSync("sleep", ["2"]);
  assert.match(l.run("ls").stderr, /removed done: its changes are in/);
  assert.ok(!existsSync(join(l.root, "work/done")));
  assert.ok(existsSync(join(l.root, "work/again")));
  assert.ok(existsSync(join(l.root, "work/open")));
  const names = JSON.parse(l.ok("--json", "ls")).checkouts;
  assert.equal(names.find((c) => c.name === "again").purge, "");
});

test("--take brings a version of a path, and LFS files come with their contents", (t) => {
  const l = homed(t, { "d/a": "one\n", "d/b": "one\n" });
  const real = "the large content\n";
  const oid = createHash("sha256").update(real).digest("hex");
  l.put(
    "big",
    `version https://git-lfs.github.com/spec/v1\noid sha256:${oid}\nsize ${real.length}\n`,
  );
  l.put(`.git/lfs/objects/${oid.slice(0, 2)}/${oid.slice(2, 4)}/${oid}`, real);
  l.git("add", "big");
  l.git("commit", "-qm", "big");
  const old = l.git("rev-parse", "HEAD");
  l.put("d/a", "two\n");
  l.git("commit", "-qam", "two");
  l.put("d/a", "staged\n");
  l.git("add", "d/a");
  l.put("d/a", "working\n");
  const at = (name, path) => readFileSync(join(l.root, "work", name, path), "utf8");

  l.ok("new", ".", "--name", "r", "--rev", "HEAD");
  assert.equal(at("r", "big"), real);
  assert.equal(l.ok("diff", "r"), "");
  l.ok("new", ".", "--name", "w", "--rev", old, "--take", ".:d/a");
  assert.equal(at("w", "d/a"), "working\n");
  assert.equal(at("w", "d/b"), "one\n");
  l.ok("new", ".", "--name", "i", "--rev", old, "--take", ":d/a");
  assert.equal(at("i", "d/a"), "staged\n");
  l.ok("new", ".", "--name", "h", "--take", "HEAD~1:d", "--take", "HEAD~1:big");
  assert.equal(at("h", "d/a"), "one\n");
  assert.equal(at("h", "big"), real);
  assert.equal(l.ok("diff", "h"), "", "a version is where the checkout starts");
  assert.notEqual(l.run("new", ".", "--name", "x", "--take", "nothing:d").status, 0);
  assert.notEqual(l.run("new", ".", "--name", "x", "--take", ":nope").status, 0);
});

test("the agent skill names only commands and options there are", (t) => {
  const l = homed(t, { a: "1\n" });
  const skill = readFileSync(join(import.meta.dirname, "skills/checkout/SKILL.md"), "utf8");
  const used = [...skill.matchAll(/(?:^ {4}|`)checkout ([a-z][a-z-]*)([^`\n]*)/gm)];
  assert.ok(used.length > 15);
  for (const [, verb, rest] of used) {
    const help = l.ok("help", verb);
    for (const [option] of rest.split(/ {3,}| -- /)[0].matchAll(/--[a-z][a-z-]+/g))
      assert.ok(help.includes(option), `${verb} has no ${option}`);
  }
});

test("ovnfs.yml rules: the first that matches wins, and predicates are understood", (t) => {
  const l = homed(t, {
    ".gitignore": "out/\n",
    "a.log": "1\n",
    "keep.log": "1\n",
    "big.bin": "x".repeat(2000),
    "c/CACHEDIR.TAG": "tag\n",
  });
  l.put("notes.txt", "untracked\n");
  l.put("out/x", "built\n");
  l.put(
    ".o2/ovnfs.yml",
    "rules: |\n  source keep.log\n  local *.log\n  hidden !tracked & *.txt\n  local size > 1kb & tracked\n  local ignored & dir\n  hidden cachedir\n",
  );
  const of = (path) => JSON.parse(l.ok("--json", "explain", ".", path)).class;
  assert.equal(of("a.log"), "local");
  assert.equal(of("keep.log"), "source");
  assert.equal(of("notes.txt"), "hidden");
  assert.equal(of("big.bin"), "local");
  assert.equal(of("c/CACHEDIR.TAG"), "hidden");
  l.ok("new", ".", "--name", "p", "--copy");
  const at = (path) => existsSync(join(l.root, "work/p", path));
  assert.ok(!at("notes.txt") && !at("c/CACHEDIR.TAG"));
  assert.equal(readFileSync(join(l.root, "work/p/out/x"), "utf8"), "built\n");
  assert.equal(l.run("explain", ".", "a", "--rule", "local (tracked").status, 2);
});

test("an idle server ends once it has no checkout", async (t) => {
  const l = homed(t, { a: "1\n" });
  const status = () => l.run("serve", "status").status;
  l.ok("new", ".", "--name", "c", "--copy");
  l.ok("serve", "start", "--idle-exit", "1s");
  await new Promise((done) => setTimeout(done, 3000));
  assert.equal(status(), 0, "it has a checkout");
  l.ok("rm", "c", "--force");
  await new Promise((done) => setTimeout(done, 4000));
  assert.equal(status(), 1);
});

test("a server killed under an NFS mount is started again by its guardian", async (t) => {
  const l = homed(t, { a: "1\n" });
  l.ok("new", ".", "--name", "c", "--lazy");
  if (!mountTable().includes(`${l.work} `) || !/nfs/i.test(mountTable()))
    return t.skip("no NFS mount here");
  const server = () => JSON.parse(l.run("--json", "serve", "status").stdout || "null");
  const first = server().pid;
  process.kill(first, "SIGKILL");
  let again;
  for (let i = 0; i < 100 && !again; i++) {
    await new Promise((done) => setTimeout(done, 200));
    const found = server();
    if (found && found.pid !== first) again = found;
  }
  assert.ok(again, "no server came back");
  assert.equal(readFileSync(join(l.work, "a"), "utf8"), "1\n");
});

test("files-only keeps a private base, tracked changes and local exclusions", (t) => {
  const l = homed(t, { a: "base\n", b: "keep\n", ".gitignore": ".env\n" });
  l.put("a", "pending\n");
  l.put("extra", "untracked\n");
  l.put(".env", "secret\n");
  const config = l.has(".git/config");
  l.ok("new", ".", "--name", "c", "--files-only");
  assert.equal(l.has(".git/config"), config);
  assert.equal(readFileSync(join(l.work, "a"), "utf8"), "pending\n");
  assert.equal(readFileSync(join(l.work, "extra"), "utf8"), "untracked\n");
  assert.ok(!existsSync(join(l.work, ".env")));
  assert.notEqual(spawnSync("git", ["status"], { cwd: l.work }).status, 0);
  l.edit("a", "candidate\n");
  l.edit("b", "update\n");
  assert.match(l.ok("diff", "c", "-p"), /candidate/);
  l.put("a", "concurrent\n");
  const before = l.state();
  assert.equal(l.run("apply", "c").status, 1);
  assert.deepEqual(l.state(), before);
  l.edit("a", "resolved\n");
  l.ok("apply", "c");
  assert.equal(l.has("a"), "resolved\n");
  assert.equal(l.has("b"), "update\n");
  assert.equal(l.has(".env"), "secret\n");
  l.ok("rm", "c");
  assert.notEqual(l.run("new", ".", "--files-only", "--lazy").status, 0);
  assert.notEqual(l.run("new", ".", "--files-only", "--rev", "HEAD").status, 0);
});
