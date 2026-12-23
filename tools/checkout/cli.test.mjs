// Runs the built program on throwaway folders. Build first:
//   blood build -o checkout && node --test cli.test.mjs
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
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
