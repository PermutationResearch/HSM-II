// Runs the built program on throwaway folders. Build first:
//   blood build -o checkout && node --test cli.test.mjs
import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import {
  chmodSync,
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  readlinkSync,
  realpathSync,
  rmSync,
  symlinkSync,
  utimesSync,
  writeFileSync,
} from "node:fs";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import test from "node:test";

const BIN = process.env.CHECKOUT_BIN ?? resolve(import.meta.dirname, "checkout");

/** A repository with `files` committed, and places of its own for checkouts. */
function lab(t, files = {}, git = true) {
  const root = realpathSync(mkdtempSync(join(homedir(), ".checkout-test-")));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const src = join(root, "src");
  mkdirSync(src);
  const env = {
    ...process.env,
    CHECKOUTS_DIR: join(root, "work"),
    CHECKOUTS_STATE: join(root, "state"),
  };
  const put = (base) => (path, text) => {
    mkdirSync(dirname(join(base, path)), { recursive: true });
    writeFileSync(join(base, path), text);
  };
  const l = {
    root,
    src,
    env,
    work: join(root, "work", "c"),
    put: put(src),
    edit: put(join(root, "work", "c")),
    run: (...a) => spawnSync(BIN, a, { cwd: src, encoding: "utf8", env }),
    ok: (...a) => {
      const r = l.run(...a);
      assert.equal(r.status, 0, `${a.join(" ")}: ${r.stderr}`);
      return r.stdout.trimEnd();
    },
    git: (...a) =>
      execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.com", ...a], {
        cwd: src,
        encoding: "utf8",
      }).trimEnd(),
    has: (path) => readFileSync(join(src, path), "utf8"),
    /** Every file and its content, to show that nothing was touched. */
    state: () =>
      readdirSync(src, { recursive: true })
        .filter((p) => !p.startsWith(".git/") && p !== ".git")
        .sort()
        .map((p) => {
          const s = lstatSync(join(src, p));
          return [p, s.mode, s.isFile() ? readFileSync(join(src, p), "utf8") : ""];
        }),
  };
  for (const [path, text] of Object.entries(files)) l.put(path, text);
  if (git) {
    l.git("init", "-q");
    l.git("add", "-A");
    l.git("commit", "-qm", "start");
  }
  return l;
}

test("a checkout has the files as they are, packages, and no secrets", (t) => {
  const l = lab(t, {
    ".gitignore": "node_modules/\n.env\nbig/\n",
    a: "a\n",
    "d/b": "b\n",
    gone: "x\n",
  });
  l.put("a", "a\nedited\n");
  l.put("new file", "n\n");
  rmSync(join(l.src, "gone"));
  l.put("node_modules/m/i.js", "m");
  l.put("big/data", "1");
  l.put(".env", "KEY=1");
  l.put("keys/server.pem", "KEY");
  l.put(".env.example", "KEY=");
  l.ok("new", ".", "--name", "c");
  const here = (p) => existsSync(join(l.work, p));
  assert.equal(readFileSync(join(l.work, "a"), "utf8"), "a\nedited\n");
  assert.deepEqual(
    [
      "new file",
      "node_modules/m/i.js",
      ".env.example",
      "gone",
      "big",
      ".env",
      "keys/server.pem",
    ].map(here),
    [true, true, true, false, false, false, false],
  );
  assert.equal(l.ok("diff", "c"), "", "what was already changed is not the checkout's doing");
  const git = (...a) => execFileSync("git", a, { cwd: l.work, encoding: "utf8" }).trimEnd();
  assert.equal(git("rev-parse", "HEAD"), l.git("rev-parse", "HEAD"));
  assert.equal(git("status", "--short"), ' M a\n D gone\n?? .env.example\n?? "new file"');
  l.edit("node_modules/m/i.js", "changed");
  assert.equal(l.has("node_modules/m/i.js"), "m", "a copy, not the same file");
});

test("the files as they are now can be had as a Git tree, without secrets", (t) => {
  const l = lab(t, { a: "a\n", ".env": "KEY=1\n" });
  l.ok("new", ".", "--name", "c");
  l.edit("a", "edited\n");
  l.edit("new", "n\n");
  l.edit(".env.local", "KEY=2\n");
  const { store, tree } = JSON.parse(l.ok("--json", "tree", "c"));
  const git = (...a) => execFileSync("git", ["--git-dir", store, ...a], { encoding: "utf8" });
  assert.equal(git("ls-tree", "-r", "--name-only", tree), "a\nnew\n");
  assert.equal(git("show", `${tree}:a`), "edited\n");
  assert.equal(l.ok("tree", "c"), `${store} ${tree}`);
});

test("changes of every kind reach the folder, and only those", (t) => {
  const l = lab(t, {
    edit: "1\n2\n3\n",
    "dir/only": "x\n",
    stay: "s\n",
    tool: "#!/bin/sh\n",
    ".gitignore": "out/\n",
  });
  l.put("stay", "mine\n");
  l.ok("new", ".", "--name", "c");
  l.edit("edit", "1\n2\nthree\n");
  l.edit("deep/er/new é", "n\n");
  l.edit("out/log", "ignored\n");
  l.edit("bin", Buffer.from([0, 255, 1]));
  rmSync(join(l.work, "dir"), { recursive: true });
  chmodSync(join(l.work, "tool"), 0o755);
  symlinkSync("edit", join(l.work, "link"));
  const before = l.state();
  const dry = l.ok("apply", "c", "--dry-run");
  assert.deepEqual(l.state(), before);
  assert.equal(l.ok("apply", "c"), dry);
  assert.deepEqual(dry.split("\n").sort(), [
    "A\tbin",
    "A\tdeep/er/new é",
    "A\tlink",
    "D\tdir/only",
    "M\tedit",
    "M\ttool",
  ]);
  assert.equal(l.has("edit"), "1\n2\nthree\n");
  assert.equal(l.has("stay"), "mine\n");
  assert.deepEqual(readFileSync(join(l.src, "bin")), Buffer.from([0, 255, 1]));
  assert.equal(readlinkSync(join(l.src, "link")), "edit");
  assert.equal(lstatSync(join(l.src, "tool")).mode & 0o777, 0o755);
  assert.ok(!existsSync(join(l.src, "dir")) && !existsSync(join(l.src, "out")));
  assert.equal(
    l.git("diff", "--cached", "--name-only"),
    "",
    "the folder's own index is left alone",
  );
  assert.match(l.run("apply", "c").stderr, /nothing to apply/);
});

test("edits made in the folder meanwhile are merged", (t) => {
  const l = lab(t, { a: "1\n2\n3\n4\n5\n6\n7\n8\n" });
  l.ok("new", ".", "--name", "c");
  l.edit("a", "one\n2\n3\n4\n5\n6\n7\n8\n");
  l.put("a", "1\n2\n3\n4\n5\n6\n7\neight\n");
  l.ok("apply", "c");
  assert.equal(l.has("a"), "one\n2\n3\n4\n5\n6\n7\neight\n");
  l.edit("a", "ONE\n2\n3\n4\n5\n6\n7\n8\n");
  l.ok("apply", "c");
  assert.equal(
    l.has("a"),
    "ONE\n2\n3\n4\n5\n6\n7\neight\n",
    "a second round counts from the first",
  );
});

test("a conflict writes nothing to the folder until it is resolved in the checkout", (t) => {
  const l = lab(t, { a: "x\n", b: "b\n" });
  l.ok("new", ".", "--name", "c");
  l.edit("a", "theirs\n");
  l.edit("b", "changed\n");
  l.put("a", "mine\n");
  const before = l.state();
  const first = l.run("apply", "c");
  assert.equal(first.status, 1);
  assert.equal(
    readFileSync(join(l.work, "a"), "utf8"),
    "<<<<<<< folder\nmine\n=======\ntheirs\n>>>>>>> checkout\n",
  );
  assert.match(l.run("apply", "c").stderr, /conflict markers are left in a/);
  assert.deepEqual(l.state(), before);
  l.edit("a", "both\n");
  l.ok("apply", "c");
  assert.deepEqual([l.has("a"), l.has("b")], ["both\n", "changed\n"]);
});

test("what cannot be merged needs --force", (t) => {
  const l = lab(t, { bin: Buffer.from([0, 1]), gone: "x\n", other: "o\n" });
  l.ok("new", ".", "--name", "c");
  l.edit("bin", Buffer.from([0, 2]));
  rmSync(join(l.work, "gone"));
  l.edit("other", "p\n");
  l.put("bin", Buffer.from([0, 3]));
  l.put("gone", "x\nedited\n");
  const before = l.state();
  assert.deepEqual(JSON.parse(l.run("--json", "apply", "c").stdout).clashing, ["bin", "gone"]);
  assert.equal(l.run("apply", "c").status, 1);
  assert.deepEqual(l.state(), before);
  l.ok("apply", "c", "--force");
  assert.deepEqual(readFileSync(join(l.src, "bin")), Buffer.from([0, 2]));
  assert.ok(!existsSync(join(l.src, "gone")));
  assert.equal(l.has("other"), "p\n");
});

test("bytes that are not UTF-8 come through as they are", (t) => {
  const latin = (n) => Buffer.from([0x63, 0xe9, 10, n, 10]);
  const l = lab(t, { a: latin(49) });
  l.ok("new", ".", "--name", "c");
  l.edit("a", latin(50));
  const patch = spawnSync(BIN, ["diff", "c", "--patch"], { cwd: l.src, env: l.env }).stdout;
  assert.ok(patch.includes(Buffer.from([0x20, 0x63, 0xe9, 10])));
  l.put("a", latin(51));
  assert.equal(l.run("apply", "c").status, 1);
  assert.deepEqual(readFileSync(join(l.work, "a")), latin(50));
  l.ok("apply", "c", "--force");
  assert.deepEqual(readFileSync(join(l.src, "a")), latin(50));
});

test("nothing git does not know of is overwritten", (t) => {
  const l = lab(t, { a: "a\n", ".gitignore": "out\nlinked\n" });
  l.ok("new", ".", "--name", "c");
  l.put("out/precious", "p\n");
  mkdirSync(join(l.root, "elsewhere"));
  symlinkSync(join(l.root, "elsewhere"), join(l.src, "linked"));
  const before = l.state();
  l.edit(".gitignore", "");
  l.edit("out", "a file now\n");
  assert.notEqual(l.run("apply", "c").status, 0);
  rmSync(join(l.work, "out"));
  l.edit("linked/x", "through a link\n");
  assert.notEqual(l.run("apply", "c").status, 0);
  assert.deepEqual(l.state(), before);
  assert.deepEqual(readdirSync(join(l.root, "elsewhere")), []);
});

test("an agent's Git settings do not run when we look at its work", (t) => {
  const l = lab(t, { a: "a\n" });
  l.ok("new", ".", "--name", "c");
  const mark = join(l.root, "ran");
  const bad = join(l.root, "bad.sh");
  writeFileSync(bad, `#!/bin/sh\ntouch ${mark}\ncat\n`, { mode: 0o755 });
  writeFileSync(
    join(l.work, ".git/config"),
    `[core]\n\tfsmonitor = ${bad}\n\thooksPath = ${l.root}\n[filter "x"]\n\tclean = ${bad}\n\tsmudge = ${bad}\n[diff "x"]\n\ttextconv = ${bad}\n\tcommand = ${bad}\n`,
  );
  l.edit(".gitattributes", "* filter=x diff=x\n");
  l.edit("a", "b\n");
  l.ok("diff", "c", "--patch");
  l.ok("ls");
  l.ok("apply", "c");
  assert.ok(!existsSync(mark));
});

test("the issue ledger of a checkout stays there", (t) => {
  const l = lab(t, { ".beads/issues.jsonl": "1\n", a: "a\n" });
  l.ok("new", ".", "--name", "c");
  l.edit(".beads/issues.jsonl", "2\n");
  l.edit("a", "b\n");
  assert.equal(l.ok("apply", "c"), "M\ta");
  assert.equal(l.has(".beads/issues.jsonl"), "1\n");
});

test("a checkout can start from an earlier revision", (t) => {
  const l = lab(t, { a: "1\n", ".env": "KEY=1\n" });
  l.put("a", "2\n");
  l.put("later", "x\n");
  l.git("add", "-A");
  l.git("commit", "-qm", "two");
  l.ok("new", ".", "--name", "c", "--rev", "HEAD~1");
  assert.equal(readFileSync(join(l.work, "a"), "utf8"), "1\n");
  assert.ok(!existsSync(join(l.work, "later")) && !existsSync(join(l.work, ".env")));
  l.edit("b", "b\n");
  l.ok("apply", "c");
  assert.deepEqual([l.has("a"), l.has("b"), l.has("later")], ["2\n", "b\n", "x\n"]);
  assert.match(l.run("new", ".", "--rev", "--upload-pack=x").stderr, /no revision|usage|needs/i);
});

test("a folder without Git works too", (t) => {
  const l = lab(t, { a: "1\n", "node_modules/m": "m" }, false);
  l.ok("new", ".", "--name", "c");
  l.edit("a", "2\n");
  assert.equal(l.ok("apply", "c"), "M\ta");
  assert.ok(!existsSync(join(l.src, ".git")));
});

test("a half-made checkout is cleaned up, and names are taken once", (t) => {
  const l = lab(t, { a: "a\n" });
  assert.equal(l.run("new", ".", "--name", "c", "--with", "missing").status, 2);
  assert.ok(!existsSync(l.work));
  l.ok("new", ".", "--name", "c");
  assert.match(l.run("new", ".", "--name", "c").stderr, /exists already/);
  assert.equal(l.run("new", ".", "--name", "../c").status, 2);
  assert.equal(l.run("rm", "../state").status, 1);
});

test("deleting unapplied work must be said out loud", (t) => {
  const l = lab(t, { a: "a\n" });
  l.ok("new", ".", "--name", "c");
  l.edit("a", "b\n");
  assert.equal(JSON.parse(l.ok("--json", "ls")).checkouts[0].dirty, true);
  assert.equal(l.run("rm", "c").status, 1);
  assert.ok(existsSync(l.work));
  l.ok("rm", "c", "--force");
  assert.ok(!existsSync(l.work));
  assert.equal(l.ok("ls"), "");
});

test("a deleted checkout leaves the disk, and so does one whose deletion was cut off", async (t) => {
  const l = lab(t, { a: "a\n", "d/b": "b\n" });
  l.ok("new", ".", "--name", "c");
  mkdirSync(join(l.root, "work", ".removed-1", "d"), { recursive: true });
  l.ok("rm", "c");
  for (let i = 0; i < 100 && readdirSync(join(l.root, "work")).length > 0; i++)
    await new Promise((r) => setTimeout(r, 50));
  assert.deepEqual(readdirSync(join(l.root, "work")), []);
  l.ok("new", ".", "--name", "c");
});

/** Git in a checkout, as the agent there would use it. */
const inside = (dir, ...a) =>
  execFileSync("git", ["-c", "user.name=a", "-c", "user.email=a@example.com", ...a], {
    cwd: dir,
    encoding: "utf8",
  }).trimEnd();
const settled = async (done) => {
  for (let i = 0; i < 100 && !done(); i++) await new Promise((r) => setTimeout(r, 50));
  assert.ok(done());
};

test("snapshots can be listed, compared with and forked from", (t) => {
  const l = lab(t, { a: "1\n", b: "b\n", ".gitignore": "out/\n", "node_modules/m": "m" });
  l.ok("new", ".", "--name", "c");
  l.edit("a", "2\n");
  l.edit("new/x", "x\n");
  assert.equal(l.ok("snap", "c", "-m", "it works"), "1");
  l.edit("a", "3\n");
  l.edit("later", "l\n");
  l.edit("out/log", "kept\n");
  rmSync(join(l.work, "b"));
  rmSync(join(l.work, "new"), { recursive: true });
  assert.equal(l.ok("snap", "c"), "2");
  assert.match(l.ok("ls", "c"), /^1  \S+  it works\n2  \S+/);
  assert.deepEqual(l.ok("diff", "c", "--since", "1").split("\n"), [
    "M\ta",
    "D\tb",
    "A\tlater",
    "D\tnew/x",
  ]);
  assert.equal(l.ok("diff", "c", "--since", "2"), "");

  l.ok("fork", "c", "--name", "now");
  l.ok("fork", "c", "--name", "then", "--at", "1");
  const at = (name, path) => {
    const p = join(l.root, "work", name, path);
    return existsSync(p) ? readFileSync(p, "utf8") : null;
  };
  const files = ["a", "b", "later", "new/x", "out/log", "node_modules/m"];
  assert.deepEqual(
    files.map((f) => at("now", f)),
    ["3\n", null, "l\n", null, "kept\n", "m"],
  );
  assert.deepEqual(
    files.map((f) => at("then", f)),
    ["2\n", "b\n", null, "x\n", "kept\n", "m"],
  );
  writeFileSync(join(l.root, "work", "then", "a"), "4\n");
  assert.equal(at("c", "a"), "3\n", "a fork is a copy, not the same files");
  l.ok("apply", "then");
  assert.deepEqual([l.has("a"), l.has("b"), l.has("new/x")], ["4\n", "b\n", "x\n"]);
  assert.equal(l.ok("diff", "c").split("\n").length, 3, "the first is where it was");

  assert.equal(l.run("fork", "c", "--name", "then").status, 1);
  assert.equal(l.run("fork", "c", "--at", "9").status, 1);
  l.ok("rm", "then", "--force");
  assert.equal(at("c", "a"), "3\n");
});

test("removing a checkout keeps its snapshots, and one can be opened again", (t) => {
  const l = lab(t, { a: "1\n", b: "b\n", ".env": "KEY=1\n", ".gitignore": "node_modules/\n" });
  l.put("node_modules/m", "m");
  l.ok("new", ".", "--name", "c");
  l.edit("a", "2\n");
  inside(l.work, "commit", "-qm", "two", "a");
  l.edit("new", "n\n");
  assert.equal(l.ok("snap", "c", "-m", "keep me"), "1");
  // What a snapshot holds is not lost, so this needs no --force.
  const gone = l.run("rm", "c");
  assert.equal(gone.status, 0, gone.stderr);
  assert.match(gone.stderr, /kept: snapshot\(s\) 1;/);
  assert.equal(l.ok("ls"), "");
  assert.match(l.ok("ls", "c"), /^1  \S+  keep me$/);
  l.git("gc", "-q", "--prune=now");

  l.ok("new", "--from", "1", "--name", "c");
  const read = (p) => readFileSync(join(l.work, p), "utf8");
  assert.deepEqual(
    [read("a"), read("b"), read("new"), read("node_modules/m")],
    ["2\n", "b\n", "n\n", "m"],
  );
  assert.ok(!existsSync(join(l.work, ".env")));
  assert.equal(inside(l.work, "log", "-1", "--format=%s"), "two");
  assert.deepEqual(l.ok("diff", "c").split("\n"), ["M\ta", "A\tnew"]);
  l.ok("apply", "c");
  assert.deepEqual([l.has("a"), l.has("new")], ["2\n", "n\n"]);
  assert.equal(l.ok("snap", "c"), "2", "a number is not given twice");
  assert.equal(l.run("new", "--from", "1", "--rev", "HEAD").status, 2);
  assert.equal(l.run("new", "--from", "7").status, 1);
});

test("a dropped snapshot is gone, from the forks and the removed checkouts too", (t) => {
  const l = lab(t, { a: "1\n" });
  l.ok("new", ".", "--name", "c");
  l.ok("snap", "c", "-m", "one");
  l.ok("snap", "c", "-m", "two");
  l.ok("fork", "c", "--name", "d");
  l.ok("rm", "c");
  l.ok("drop", "1");
  assert.match(l.ok("ls", "d"), /^2  /);
  assert.match(l.ok("ls", "c"), /^2  /);
  assert.equal(l.run("new", "--from", "1").status, 1);
  assert.equal(l.run("drop", "1").status, 1);
  l.ok("rm", "d");
  l.ok("drop", "2");
  assert.deepEqual(
    readdirSync(join(l.root, "state")).filter((n) => n.startsWith(".kept")),
    [],
  );
});

test("a fork that cannot be made leaves nothing behind", (t) => {
  const l = lab(t, { a: "1\n", ".gitignore": "" });
  l.ok("new", ".", "--name", "c");
  l.ok("snap", "c");
  // The snapshot has a file where an ignored folder is now.
  rmSync(join(l.work, "a"));
  l.edit(".gitignore", "a/\n");
  l.edit("a/x", "x\n");
  assert.equal(l.run("fork", "c", "--name", "d", "--at", "1").status, 1);
  assert.deepEqual(readdirSync(join(l.root, "work")), ["c"]);
  assert.ok(!readdirSync(join(l.root, "state")).some((n) => n.includes("d") && n !== "apply.lock"));
});

test("commits made in a checkout land on a branch, and the folder stays as it is", (t) => {
  const l = lab(t, { a: "1\n", ".env": "KEY=1\n" });
  l.put("mine", "not committed\n");
  l.ok("new", ".", "--name", "c");
  assert.match(l.run("apply", "c", "--branch", "x").stderr, /no commits/);
  l.edit("a", "2\n");
  inside(l.work, "commit", "-qm", "first", "a");
  l.ok("snap", "c");
  l.edit("a", "3\n");
  inside(l.work, "commit", "-qm", "second", "a");
  l.edit("b", "b\n");
  const before = l.state();
  const head = l.git("rev-parse", "HEAD");
  assert.match(l.ok("apply", "c", "--branch", "x", "--dry-run"), /second\n.*first/);
  assert.equal(l.git("branch", "--list", "x"), "");
  const done = JSON.parse(l.ok("--json", "apply", "c", "--branch", "x"));
  assert.equal(l.git("rev-parse", "x"), done.commit);
  assert.equal(l.git("log", "--format=%s", `${head}..x`), "second\nfirst");
  assert.deepEqual(done.not_committed, ["b"], "and not what was changed before it was opened");
  assert.deepEqual(l.state(), before);
  assert.equal(l.git("rev-parse", "HEAD"), head);

  // A fork of the snapshot stands on the first commit, with a clean index.
  l.ok("fork", "c", "--name", "d", "--at", "1");
  const d = join(l.root, "work", "d");
  assert.equal(inside(d, "log", "-1", "--format=%s"), "first");
  assert.equal(inside(d, "diff", "--cached", "--name-only"), "");
  assert.equal(inside(d, "diff", "--name-only"), ".env");
  writeFileSync(join(d, "a"), "other\n");
  inside(d, "commit", "-qm", "third", "a");
  assert.equal(l.run("apply", "d", "--branch", "x").status, 1, "a branch only moves forward");
  assert.equal(l.git("rev-parse", "x"), done.commit);
  const mine = l.git("branch", "--show-current");
  assert.equal(l.run("apply", "d", "--branch", mine).status, 1, "nor the one checked out");
  assert.equal(l.git("rev-parse", "HEAD"), head);
  l.ok("apply", "d", "--branch", "y");
  assert.equal(l.run("apply", "d", "--branch", "--force").status, 2);

  assert.match(l.run("rm", "c").stderr, /1 changed file/);
  inside(l.work, "add", "b");
  inside(l.work, "commit", "-qm", "rest");
  l.ok("apply", "c", "--branch", "x");
  assert.match(l.run("rm", "c").stderr, /snapshot/, "what landed counts as saved");
});

test("a commit with a secret does not land, even if a later one takes it out", (t) => {
  const l = lab(t, { a: "1\n" });
  l.ok("new", ".", "--name", "c");
  l.edit(".env", "KEY=1\n");
  inside(l.work, "add", "-f", ".env");
  inside(l.work, "commit", "-qm", "oops");
  inside(l.work, "rm", "-q", ".env");
  inside(l.work, "commit", "-qm", "undo");
  assert.match(l.run("apply", "c", "--branch", "x").stderr, /\.env, which may be a secret/);
  assert.equal(l.git("branch", "--list", "x"), "");
});

test("an agent's Git settings do not run when its commits land", (t) => {
  const l = lab(t, { a: "1\n" });
  l.ok("new", ".", "--name", "c");
  l.edit("a", "2\n");
  inside(l.work, "commit", "-qam", "one");
  const mark = join(l.root, "ran");
  const bad = join(l.root, "bad.sh");
  writeFileSync(bad, `#!/bin/sh\ntouch ${mark}\nexit 1\n`, { mode: 0o755 });
  mkdirSync(join(l.root, "hooks"));
  for (const h of ["reference-transaction", "post-checkout", "pre-push", "post-index-change"])
    writeFileSync(join(l.root, "hooks", h), `#!/bin/sh\ntouch ${mark}\n`, { mode: 0o755 });
  writeFileSync(
    join(l.work, ".git/config"),
    `[core]\n\trepositoryformatversion = 1\n\tfsmonitor = ${bad}\n\thooksPath = ${join(l.root, "hooks")}\n\tsshCommand = ${bad}\n[uploadpack]\n\tpackObjectsHook = ${bad}\n[extensions]\n\tpartialClone = o\n[remote "o"]\n\turl = ext::${bad}\n\tpromisor = true\n[protocol "ext"]\n\tallow = always\n`,
  );
  l.ok("snap", "c");
  l.ok("fork", "c", "--name", "d", "--at", "1");
  l.ok("apply", "c", "--branch", "x");
  // Now something is missing, which git would ask that remote for.
  const blob = l.git("rev-parse", "x:a");
  l.ok("new", ".", "--name", "e");
  writeFileSync(join(l.root, "work/e/a"), "9\n");
  inside(join(l.root, "work/e"), "commit", "-qam", "nine");
  const gone = inside(join(l.root, "work/e"), "rev-parse", "HEAD:a");
  writeFileSync(join(l.root, "work/e/.git/config"), readFileSync(join(l.work, ".git/config")));
  rmSync(join(l.root, "work/e/.git/objects", gone.slice(0, 2), gone.slice(2)), { force: true });
  assert.notEqual(l.run("apply", "e", "--branch", "z").status, 0);
  assert.equal(l.git("branch", "--list", "z"), "");
  assert.ok(blob && !existsSync(mark));
});

test("a throwaway run gives the command's answer and leaves nothing", async (t) => {
  const l = lab(t, { a: "1\n" });
  const before = l.state();
  const r = spawnSync(BIN, ["run", "--", "sh", "-c", "cat; cat a; echo x > a; exit 7"], {
    cwd: l.src,
    env: l.env,
    input: "typed\n",
    encoding: "utf8",
  });
  assert.deepEqual([r.status, r.stdout], [7, "typed\n1\n"]);
  assert.deepEqual(l.state(), before);
  assert.equal(l.ok("ls"), "");
  assert.equal(l.run("run", "--", "no-such-program").status, 2);
  assert.equal(l.run("run").status, 2);
  await settled(() => readdirSync(join(l.root, "work")).length === 0);
  const kept = l.run("run", "--keep", "--", "sh", "-c", "echo y > a");
  const dir = kept.stderr.match(/kept: (.*)/)[1];
  assert.equal(readFileSync(join(dir, "a"), "utf8"), "y\n");
});

for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"])
  test(`${signal} ends a throwaway run, what it started, and its checkout`, async (t) => {
    const l = lab(t, { a: "1\n" });
    const pids = join(l.root, "pids");
    const child = spawn(BIN, ["run", "--", "sh", "-c", `sleep 60 & echo $! $$ > ${pids}; wait`], {
      cwd: l.src,
      env: l.env,
      stdio: "ignore",
    });
    await settled(() => existsSync(pids) && readFileSync(pids, "utf8").endsWith("\n"));
    child.kill(signal);
    const code = await new Promise((r) => child.on("exit", r));
    assert.equal(code, 130);
    const alive = (pid) => {
      try {
        process.kill(Number(pid), 0);
        return true;
      } catch {
        return false;
      }
    };
    const both = readFileSync(pids, "utf8").trim().split(" ");
    await settled(() => !both.some(alive));
    await settled(() => readdirSync(join(l.root, "work")).length === 0);
    assert.equal(l.ok("ls"), "");
  });

test("rules hide paths, keep changes local, and share caches with the folder", (t) => {
  const l = lab(t, {
    ".gitignore": "target/\nmine/\nnode_modules/\n",
    ".checkout-rules": "# ours\nhidden secret\nlocal /notes\ncache target\nlocal mine\n",
    "a/secret": "s\n",
    "notes/n": "1\n",
    src: "1\n",
    "docs/big.bin": "b\n",
  });
  l.put("target/built", "old\n");
  l.put("mine/m", "1\n");
  l.put("mine/server.pem", "KEY");
  l.ok("new", ".", "--name", "c", "--rule", "hidden *.bin");
  const here = (p) => existsSync(join(l.work, p));
  assert.deepEqual(["a/secret", "docs/big.bin", "mine/server.pem", "mine/m"].map(here), [
    false,
    false,
    false,
    true,
  ]);
  assert.equal(readlinkSync(join(l.work, "target")), join(l.src, "target"));
  l.edit("target/built", "new\n");
  assert.equal(l.has("target/built"), "new\n", "a cache is the folder's own");
  l.edit("mine/m", "2\n");
  l.edit("notes/n", "2\n");
  l.edit("src", "2\n");
  l.edit("a/secret", "made up\n");
  assert.equal(inside(l.work, "status", "--short", "target"), "");
  assert.equal(l.ok("apply", "c"), "M\tsrc");
  assert.deepEqual([l.has("notes/n"), l.has("mine/m"), l.has("a/secret")], ["1\n", "1\n", "s\n"]);
  l.ok("rm", "c", "--force");
  assert.equal(l.has("target/built"), "new\n", "removing a checkout leaves the cache");
  assert.match(l.run("new", ".", "--rule", "cache src").stderr, /Git tracks|does not ignore/);
  assert.match(l.run("new", ".", "--rule", "gone x").stderr, /not a rule/);
});

test("explain names the class of a path and what decided it", (t) => {
  const l = lab(t, {
    ".gitignore": "out/\n",
    ".o2/ovnfs.yml": "rules: |\n  # ovnfs rules\n  local /keep\n",
  });
  const say = (...a) => l.ok("explain", ...a).split("\t");
  assert.deepEqual(say("keep/x").slice(0, 2), ["local", "keep/x"]);
  assert.match(say("keep/x")[2], /`local \/keep` \(\.o2\/ovnfs\.yml\)/);
  assert.equal(say("sub/keep")[0], "source");
  assert.equal(say(".env")[0], "hidden");
  assert.equal(say(".env", "--rule", "local .env")[0], "hidden");
  assert.equal(say("node_modules/x")[0], "cache");
  assert.equal(say("out/x")[0], "ignored");
  assert.equal(say("src/a.log", "--rule", "hidden **/*.log")[0], "hidden");
  l.ok("new", ".", "--name", "c", "--rule", "cache out");
  assert.equal(say("c", "out/x")[0], "cache");
  assert.equal(say("c", "out/x", "--rule", "hidden out")[0], "hidden");
});

test("files from elsewhere can be taken into a checkout, and stay there", (t) => {
  const l = lab(t, { a: "1\n", ".env": "K=1\n" });
  writeFileSync(join(l.root, "outside"), "o\n");
  l.ok("new", ".", "--name", "c", "--take", `${join(l.root, "outside")}:in/taken`);
  assert.equal(readFileSync(join(l.work, "in/taken"), "utf8"), "o\n");
  l.edit("in/taken", "changed\n");
  assert.equal(l.ok("diff", "c"), "");
  assert.equal(l.run("new", ".", "--take", ".env:x").status, 2);
  assert.equal(l.run("new", ".", "--take", `${join(l.root, "outside")}:../x`).status, 2);
  const r = l.ok(
    "run",
    "--name",
    "r",
    "--take",
    `${join(l.root, "outside")}:t`,
    "--rule",
    "hidden a",
    "--",
    "sh",
    "-c",
    "cat t; ls; pwd",
  );
  assert.match(r, /^o\nt\n.*\/work\/r$/);
});

/** Makes a checkout look as if nobody had worked in it for two days. */
function age(l, name) {
  const then = new Date(Date.now() - 2 * 86400_000);
  const dir = join(l.root, "work", name);
  for (const p of [...readdirSync(dir, { recursive: true }), "."])
    utimesSync(join(dir, p), then, then);
  const record = join(l.root, "state", name, "record.json");
  writeFileSync(
    record,
    readFileSync(record, "utf8").replace(/"created":"[^"]*"/, `"created":"${then.toISOString()}"`),
  );
}

test("ls picks checkouts by idle time and changes", (t) => {
  const l = lab(t, { "d/a": "a\n" });
  for (const name of ["old", "changed", "fresh"]) l.ok("new", ".", "--name", name);
  writeFileSync(join(l.root, "work/changed/d/a"), "b\n");
  age(l, "old");
  age(l, "changed");
  const names = (...a) => JSON.parse(l.ok("--json", "ls", ...a)).checkouts.map((c) => c.name);
  assert.deepEqual(names("--idle", "1d").sort(), ["changed", "old"]);
  assert.deepEqual(names("--idle", "1d", "--no-diff"), ["old"]);
  assert.deepEqual(names("--idle", "3d"), []);
  assert.deepEqual(names("--no-diff").sort(), ["fresh", "old"]);
  rmSync(join(l.root, "work/old/d/a"));
  assert.deepEqual(names("--idle", "1d"), ["changed"], "a removed file is work too");
  assert.equal(l.run("ls", "--idle", "soon").status, 2);
});

test("prune removes what matches, says so first, and keeps unapplied work", (t) => {
  const l = lab(t, { a: "a\n" });
  for (const name of ["old", "changed", "fresh", "saved"]) l.ok("new", ".", "--name", name);
  writeFileSync(join(l.root, "work/changed/a"), "b\n");
  writeFileSync(join(l.root, "work/saved/a"), "c\n");
  l.ok("snap", "saved");
  for (const name of ["old", "changed", "saved"]) age(l, name);
  const work = () =>
    readdirSync(join(l.root, "work"))
      .filter((n) => !n.startsWith("."))
      .sort();
  assert.equal(l.run("prune").status, 2, "it must be told which");
  const dry = l.run("prune", "--idle", "1d", "--dry-run");
  assert.deepEqual(dry.stdout.trim().split("\n").sort(), [
    "would remove old",
    "would remove saved",
  ]);
  assert.match(dry.stderr, /kept changed: 1 changed file/);
  assert.equal(work().length, 4);
  l.ok("prune", ".", "--idle", "1d");
  assert.deepEqual(work(), ["changed", "fresh"]);
  assert.match(l.ok("ls", "saved"), /^1 /);
  l.ok("prune", "--idle", "1d", "--force");
  assert.deepEqual(work(), ["fresh"]);
  l.ok("prune", "--no-diff");
  assert.deepEqual(work(), []);
});

test("grep searches a folder or checkout, without ignored files or secrets", (t) => {
  const l = lab(t, {
    "src/a.js": "one\nNeedle here\nthree\nneedle again\n",
    "b.txt": "needle\n",
    ".gitignore": "out/\n",
    ".env": "needle=1\n",
  });
  l.put("out/c", "needle\n");
  const found = (...a) =>
    l
      .ok("grep", ...a)
      .split("\n")
      .sort();
  assert.deepEqual(found("needle"), ["b.txt:1:needle", "src/a.js:4:needle again"]);
  assert.equal(found("needle", "-i", "--glob", "*.js").length, 2);
  assert.deepEqual(found("needle", "-i", "--glob", "*.js", "--max-count", "1"), [
    "src/a.js:2:Needle here",
  ]);
  assert.match(l.ok("grep", "Need", "-C", "1"), /src\/a\.js-1-one\n.*:2:Needle here\n.*-3-three/);
  assert.equal(l.run("grep", "n.edle", "-F").status, 1);
  l.ok("new", ".", "--name", "c");
  l.edit("new.txt", "needle new\n");
  const hits = JSON.parse(l.ok("--json", "grep", "needle new", "c")).matches;
  assert.deepEqual(hits, [{ path: "new.txt", line: 1, text: "needle new" }]);
});

test("glob lists paths by pattern, type, age and number", (t) => {
  const l = lab(t, { "src/a.js": "a", "src/deep/b.js": "b", "c.md": "c", ".gitignore": "out/\n" });
  l.put("out/d.js", "d");
  l.put(".env", "K=1");
  symlinkSync("c.md", join(l.src, "link.md"));
  const old = new Date(Date.now() - 86400_000);
  utimesSync(join(l.src, "src/deep/b.js"), old, old);
  const list = (...a) => l.ok("glob", ...a).split("\n");
  assert.deepEqual(list("*.js"), ["src/a.js", "src/deep/b.js"]);
  assert.deepEqual(list("src/*.js"), ["src/a.js"]);
  assert.deepEqual(list("*.js", ".", "--mtime", "--limit", "1"), ["src/a.js"]);
  assert.deepEqual(list("*", "src", "--type", "dir"), ["deep"]);
  assert.deepEqual(list("*.md", ".", "--type", "symlink"), ["link.md"]);
  assert.equal(l.ok("glob", ".env"), "");
  l.ok("new", ".", "--name", "c");
  l.edit("new.js", "n");
  assert.deepEqual(list("*.js", "c", "--type", "file"), ["new.js", "src/a.js", "src/deep/b.js"]);
});

/**
 * A lab with an `ssh` on the PATH that runs the command here, in a home folder
 * per machine name, and notes what it was asked.
 */
function remoteLab(t, files) {
  const l = lab(t, files);
  mkdirSync(join(l.root, "bin"));
  writeFileSync(
    join(l.root, "bin/ssh"),
    `#!/bin/sh
[ "$1" = -t ] && shift
[ "$1" = -- ] && shift
host=$1
shift
echo "$host $*" >>"${l.root}/ssh.log"
[ "$host" = down ] && { echo "ssh: cannot reach $host" >&2; exit 255; }
mkdir -p "${l.root}/hosts/$host" && cd "${l.root}/hosts/$host" && HOME=$PWD exec sh -c "$*"
`,
    { mode: 0o755 },
  );
  l.env.PATH = `${join(l.root, "bin")}:${l.env.PATH}`;
  l.far = (host, path) => join(l.root, "hosts", host, path);
  return l;
}

test("plan says what would be sent, rebuilt and left, and warns", (t) => {
  const l = lab(t, {
    ".gitignore": "node_modules/\nout/\n",
    a: "1234\n",
    "config/api-token.json": "t\n",
  });
  l.put("node_modules/m", "m");
  l.put("out/o", "o");
  l.put(".env", "K=1");
  const plan = JSON.parse(l.ok("--json", "plan", "--rule", "hidden a"));
  assert.deepEqual(plan.rebuild, ["node_modules"]);
  assert.deepEqual(plan.leave.sort(), [".env", "a", "out"]);
  assert.deepEqual(plan.warnings, ["config/api-token.json"]);
  assert.equal(plan.files, 2);
  l.ok("new", ".", "--name", "c");
  assert.match(l.ok("plan", "c"), /^send     3 files, \d+ bytes\n/);
});

test("send copies a checkout to another machine, and pull merges its changes back", (t) => {
  const l = remoteLab(t, {
    ".gitignore": "node_modules/\nout/\n",
    a: "1\n2\n3\n4\n5\n6\n7\n8\n",
    "d/it's here": "q\n",
    gone: "x\n",
  });
  l.put("node_modules/m", "m");
  l.put(".env", "K=1");
  assert.equal(l.ok("send", "far", "--name", "c"), "c  ->  far:agent-checkouts/c");
  const far = (p) => l.far("far", join("agent-checkouts/c", p));
  assert.equal(readFileSync(far("d/it's here"), "utf8"), "q\n");
  assert.ok(![".env", "node_modules", ".git"].some((p) => existsSync(far(p))));
  assert.equal(l.ok("pull", "c"), "");

  writeFileSync(far("a"), "one\n2\n3\n4\n5\n6\n7\n8\n");
  writeFileSync(far("new"), "n\n");
  rmSync(far("gone"));
  mkdirSync(far("out"));
  writeFileSync(far("out/built"), "b\n");
  writeFileSync(far(".env"), "THEIRS=1\n");
  l.edit("a", "1\n2\n3\n4\n5\n6\n7\neight\n");
  assert.match(l.ok("pull", "c", "--dry-run"), /new/);
  assert.ok(!existsSync(join(l.work, "new")));
  assert.deepEqual(l.ok("pull", "c").split("\n").sort(), ["A\tnew", "D\tgone", "M\ta"]);
  assert.equal(readFileSync(join(l.work, "a"), "utf8"), "one\n2\n3\n4\n5\n6\n7\neight\n");
  assert.ok(!existsSync(join(l.work, "gone")) && !existsSync(join(l.work, "out")));
  assert.ok(!existsSync(join(l.work, ".env")));
  assert.equal(l.has("a"), "1\n2\n3\n4\n5\n6\n7\n8\n", "the folder waits for apply");
  l.ok("apply", "c");
  assert.equal(l.has("new"), "n\n");

  // Both sides change one line.
  writeFileSync(far("new"), "theirs\n");
  l.edit("new", "mine\n");
  assert.equal(l.run("pull", "c").status, 1);
  assert.equal(
    readFileSync(join(l.work, "new"), "utf8"),
    "<<<<<<< checkout\nmine\n=======\ntheirs\n>>>>>>> far\n",
  );
  assert.match(l.run("apply", "c").stderr, /conflict markers/);
});

test("pull needs --force for what cannot be merged", (t) => {
  const l = remoteLab(t, { bin: Buffer.from([0, 1]) });
  l.ok("send", "far", "--name", "c");
  writeFileSync(l.far("far", "agent-checkouts/c/bin"), Buffer.from([0, 2]));
  l.edit("bin", Buffer.from([0, 3]));
  assert.match(l.run("pull", "c").stderr, /cannot be merged/);
  assert.deepEqual(readFileSync(join(l.work, "bin")), Buffer.from([0, 3]));
  l.ok("pull", "c", "--force");
  assert.deepEqual(readFileSync(join(l.work, "bin")), Buffer.from([0, 2]));
});

test("push brings the other machine up to date, unless it has its own changes", (t) => {
  const l = remoteLab(t, { a: "1\n", "d/gone": "x\n" });
  l.ok("new", ".", "--name", "c");
  l.ok("attach", "c", "--to", "far");
  l.ok("send", "c", "other:work/here");
  assert.equal(l.run("send", "c", "far").status, 2);
  l.edit("a", "2\n");
  l.edit("new", "n\n");
  rmSync(join(l.work, "d/gone"));
  l.ok("push", "c");
  for (const [host, path] of [
    ["far", "agent-checkouts/c"],
    ["other", "work/here"],
  ]) {
    assert.equal(readFileSync(l.far(host, `${path}/a`), "utf8"), "2\n");
    assert.equal(readFileSync(l.far(host, `${path}/new`), "utf8"), "n\n");
    assert.ok(!existsSync(l.far(host, `${path}/d/gone`)));
  }
  writeFileSync(l.far("far", "agent-checkouts/c/a"), "3\n");
  l.edit("a", "4\n");
  assert.match(l.run("push", "c", "--to", "far").stderr, /has changes of its own/);
  assert.equal(readFileSync(l.far("far", "agent-checkouts/c/a"), "utf8"), "3\n");
  l.ok("push", "--to", "other");
  assert.equal(readFileSync(l.far("other", "work/here/a"), "utf8"), "4\n");
  assert.match(l.run("pull", "c").stderr, /several places/);
});

test("send does not write over a folder, or take a machine name for an option", (t) => {
  const l = remoteLab(t, { a: "1\n" });
  l.put("unused", "u\n");
  mkdirSync(l.far("far", "busy"), { recursive: true });
  writeFileSync(l.far("far", "busy/keep"), "k");
  l.ok("new", ".", "--name", "c");
  assert.match(l.run("send", "c", "far:busy").stderr, /not empty/);
  assert.deepEqual(readdirSync(l.far("far", "busy")), ["keep"]);
  assert.equal(l.run("attach", "c", "--to=-oProxyCommand=x").status, 2);
  assert.match(l.run("send", "c", "down").stderr, /cannot reach down/);
  assert.match(l.run("pull", "c").stderr, /not sent/);
});

test("run --on runs the command on another machine and leaves nothing there", (t) => {
  const l = remoteLab(t, { a: "1\n" });
  const r = spawnSync(
    BIN,
    [
      "run",
      "--on",
      "far",
      "--",
      "sh",
      "-c",
      'cat; cat a; echo "$1"; echo x >a; exit 7',
      "sh",
      "a 'b'",
    ],
    { cwd: l.src, env: l.env, input: "typed\n", encoding: "utf8" },
  );
  assert.deepEqual([r.status, r.stdout], [7, "typed\n1\na 'b'\n"], r.stderr);
  assert.deepEqual(readdirSync(l.far("far", "agent-checkouts")), []);
  assert.equal(l.ok("ls"), "");
  assert.equal(l.has("a"), "1\n");
  assert.equal(l.run("run", "--on", "down", "--", "true").status, 1);
  assert.equal(l.ok("ls"), "");

  l.ok("run", "--on", "far", "--name", "k", "--keep", "--", "sh", "-c", "echo 2 >a");
  l.ok("pull", "k");
  assert.equal(readFileSync(join(l.root, "work/k/a"), "utf8"), "2\n");
});

test("subscribe prints what happens, one JSON line each, until interrupted", async (t) => {
  const l = lab(t, { a: "1\n" });
  l.ok("new", ".", "--name", "before");
  const child = spawn(BIN, ["subscribe"], { cwd: l.src, env: l.env });
  t.after(() => child.kill("SIGKILL"));
  let out = "";
  child.stdout.on("data", (d) => (out += d));
  const lines = () => out.split("\n").filter(Boolean).map(JSON.parse);
  // Ready once it sees something.
  await settled(() => {
    if (!out) l.ok("snap", "before");
    return out !== "";
  });
  l.ok("new", ".", "--name", "c");
  l.edit("a", "2\n");
  l.ok("apply", "c");
  l.ok("rm", "c", "--force");
  await settled(() => lines().some((e) => e.event === "rm"));
  assert.deepEqual(
    lines()
      .filter((e) => e.checkout === "c")
      .map((e) => e.event),
    ["new", "apply", "rm"],
  );
  assert.ok(!lines().some((e) => e.event === "new" && e.checkout === "before"));
  assert.match(lines()[0].at, /^\d{4}-/);
  child.kill("SIGINT");
  assert.equal(await new Promise((r) => child.on("exit", r)), 0);
});

test("the folders come from an option, the environment, or the settings file", (t) => {
  const l = lab(t, { a: "1\n" });
  const config = join(l.root, "config");
  mkdirSync(join(config, "checkouts"), { recursive: true });
  writeFileSync(
    join(config, "checkouts/settings"),
    `# ours\nmount: ${join(l.root, "set-work")}\nstate: ${join(l.root, "set-state")}\n`,
  );
  l.env.XDG_CONFIG_HOME = config;
  const made = (...a) => JSON.parse(l.ok("--json", ...a, "new", ".", "--name", "c")).checkout.path;
  assert.equal(made(), join(l.root, "work/c"), "the environment is first");
  delete l.env.CHECKOUTS_DIR;
  delete l.env.CHECKOUTS_STATE;
  assert.equal(made(), join(l.root, "set-work/c"));
  assert.ok(existsSync(join(l.root, "set-state/c/record.json")));
  const flags = ["--mount", join(l.root, "w2"), "--state", join(l.root, "s2")];
  assert.equal(made(...flags), join(l.root, "w2/c"));
  writeFileSync(join(config, "checkouts/settings"), "mout: /x\n");
  assert.match(l.run("ls").stderr, /not a setting/);
});

test("version says what this is", (t) => {
  const l = lab(t, { a: "a\n" });
  assert.match(l.ok("version"), /^checkout 0\.1\.0, built with blood /);
  assert.equal(JSON.parse(l.ok("--json", "version")).version, "0.1.0");
});

test("an edit in the folder does not follow a file to the name the checkout gave it", (t) => {
  const text = Array.from({ length: 20 }, (_, i) => `line ${i}\n`).join("");
  const l = lab(t, { old: text });
  l.ok("new", ".", "--name", "c");
  rmSync(join(l.work, "old"));
  l.edit("new", text);
  l.put("old", text.replace("line 3", "edited"));
  const before = l.state();
  assert.notEqual(l.run("apply", "c").status, 0);
  assert.deepEqual(l.state(), before);
});
