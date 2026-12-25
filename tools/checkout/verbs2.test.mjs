// The verbs as ovnfs's have them, where the audit found them apart.
//   blood build -o checkout && node --test verbs2.test.mjs
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { BIN, lab } from "./lab.mjs";

const inside = (cwd, ...a) =>
  execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.com", ...a], {
    cwd,
    encoding: "utf8",
  }).trim();

test("a checkout is on the folder's branch, or the one asked for", (t) => {
  const l = lab(t, { a: "1\n" });
  l.git("branch", "other");
  l.git("tag", "v1");
  const head = (name) =>
    spawnSync("git", ["symbolic-ref", "-q", "HEAD"], {
      cwd: join(l.root, "work", name),
      encoding: "utf8",
    }).stdout.trim();
  const mine = `refs/heads/${l.git("branch", "--show-current")}`;
  const asked = [
    ["plain", [], mine],
    ["short", ["--rev", "other"], "refs/heads/other"],
    ["long", ["--rev", "refs/heads/other"], "refs/heads/other"],
    ["tag", ["--rev", "v1"], ""],
    ["at", ["--rev", "HEAD"], ""],
    ["commit", ["--rev", l.git("rev-parse", "HEAD")], ""],
  ];
  for (const [name, rev, want] of asked) {
    l.ok("new", ".", "--name", name, ...rev);
    assert.equal(head(name), want, name);
  }
});

test("run takes the folder before --, starts where it was asked from, and names the checkout", (t) => {
  const l = lab(t, { a: "1\n", "d/b": "2\n" });
  const say = 'printf "%s|%s|" "$OVNFS_CHECKOUT" "$(pwd)"; ls';
  const [name, at, ...files] = l.ok("run", "--name", "r", "--", "sh", "-c", say).split(/[|\n]/);
  assert.equal(name, "r");
  assert.equal(at, join(l.root, "work", "r"));
  assert.deepEqual(files, ["a", "d"]);
  assert.equal(l.ok("run", ".", "--", "cat", "a"), "1");
  assert.equal(l.ok("run", "d", "--", "cat", "b"), "2");
  const below = spawnSync(BIN, ["run", "--name", "s", "--keep", "--", "sh", "-c", say], {
    cwd: join(l.src, "d"),
    env: l.env,
    encoding: "utf8",
  });
  assert.equal(below.status, 0, below.stderr);
  assert.equal(below.stdout.split("|")[1], join(l.root, "work", "s", "d"));
  assert.match(below.stderr, /kept: s at /);
});

/** A folder, and a checkout with one commit that changes `a` and adds `added`. */
const committed = (t) => {
  const l = lab(t, { a: "1\n", keep: "k\n" });
  l.ok("new", ".", "--name", "c");
  l.edit("a", "2\n");
  l.edit("added", "n\n");
  inside(l.work, "add", "a", "added");
  inside(l.work, "commit", "-qm", "two");
  const branch = l.git("branch", "--show-current");
  return { l, branch, apply: (...a) => l.run("apply", "c", "--branch", branch, ...a) };
};

test("apply --branch onto the checked-out branch of a clean folder moves its files", (t) => {
  const { l, apply } = committed(t);
  assert.equal(apply("--dry-run").status, 0);
  assert.equal(l.git("log", "--format=%s"), "start");
  assert.equal(l.has("a"), "1\n");
  const done = apply();
  assert.equal(done.status, 0, done.stderr);
  assert.equal(l.git("log", "--format=%s"), "two\nstart");
  assert.equal(l.has("a"), "2\n");
  assert.equal(l.has("added"), "n\n");
  assert.equal(l.git("status", "--porcelain"), "");
});

test("apply --branch onto the checked-out branch keeps work in other files", (t) => {
  const { l, apply } = committed(t);
  l.put("keep", "mine\n");
  l.put("untracked", "u\n");
  const done = apply();
  assert.equal(done.status, 0, done.stderr);
  assert.equal(l.has("a"), "2\n");
  assert.equal(l.has("keep"), "mine\n");
  assert.equal(l.git("status", "--porcelain"), " M keep\n?? untracked");
});

test("apply --branch refuses uncommitted work in the files the commits change", (t) => {
  const { l, apply } = committed(t);
  const refused = (names) => {
    const before = [l.git("rev-parse", "HEAD"), l.git("status", "--porcelain")];
    for (const extra of [[], ["--dry-run"]]) {
      const said = apply(...extra);
      assert.equal(said.status, 1, said.stderr);
      assert.match(said.stderr, names);
    }
    assert.deepEqual([l.git("rev-parse", "HEAD"), l.git("status", "--porcelain")], before);
  };
  l.put("a", "mine\n");
  refused(/changes to a;/);
  l.git("add", "a");
  refused(/changes to a;/);
  // Staged and then undone in the folder: the staged version would be lost.
  l.put("a", "1\n");
  refused(/changes to a;/);
  l.git("add", "a");
  l.put("added", "my own\n");
  refused(/changes to added;/);
  assert.equal(l.has("added"), "my own\n");
});

test("start and restart name the socket, and rm and drop answer as JSON", (t) => {
  const l = lab(t, { a: "1\n" });
  l.ok("new", ".", "--name", "c", "--copy");
  for (const verb of ["start", "restart"]) {
    const said = JSON.parse(l.ok("--json", "serve", verb));
    assert.equal(said.socket, JSON.parse(l.ok("--json", "serve", "status")).socket);
    assert.ok(said.socket);
  }
  assert.equal(l.ok("snap", "c"), "1");
  assert.deepEqual(JSON.parse(l.ok("--json", "rm", "c")), {});
  assert.deepEqual(JSON.parse(l.ok("--json", "drop", "1")), {});
});

for (const how of ["--copy", "--lazy"]) {
  test(`grep reads Perl's patterns, honours .ignore and fails only on errors (${how})`, (t) => {
    const l = lab(t, {
      a: "id 4711\nplain\n",
      "d/b": "id 12\n",
      "d/skip/c": "id 13\n",
      "d/.ignore": "skip/\n",
      "e.log": "id 14\n",
      "keep.log": "id 15\n",
      ".ignore": "*.log\n!keep.log\n",
    });
    const made = l.run("new", ".", "--name", "c", how);
    if (how === "--lazy" && made.status !== 0) return t.skip("nothing can be mounted here");
    assert.equal(made.status, 0, made.stderr);
    for (const where of [".", "c"]) {
      const lines = (...a) =>
        l
          .ok("grep", ...a)
          .split("\n")
          .filter(Boolean)
          .sort();
      assert.deepEqual(lines("id \\d+", where), ["a:1:id 4711", "d/b:1:id 12", "keep.log:1:id 15"]);
      assert.equal(lines("id \\d+", where, "--no-ignore").length, 5);
      assert.deepEqual(lines("\\bpl\\w+?n\\b", where), ["a:2:plain"]);
      assert.deepEqual(lines("nowhere", where), []);
      assert.deepEqual(l.ok("glob", "**/*.log", where), "keep.log");
      const bad = l.run("grep", "(unclosed", where);
      assert.equal(bad.status, 2, bad.stdout);
      assert.match(bad.stderr, /grep/);
    }
  });
}
