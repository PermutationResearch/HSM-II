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
  const [name, at, ...files] = l
    .ok("run", "--name", "r", "--", "sh", "-c", say)
    .split(/[|\n]/);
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

test("apply --branch moves the checked-out branch forward and writes no file", (t) => {
  const l = lab(t, { a: "1\n", keep: "k\n" });
  const mine = l.git("branch", "--show-current");
  l.ok("new", ".", "--name", "c");
  l.edit("a", "2\n");
  l.edit("added", "n\n");
  inside(l.work, "add", "a", "added");
  inside(l.work, "commit", "-qm", "two");
  l.put("keep", "staged here\n");
  l.git("add", "keep");
  l.ok("apply", "c", "--branch", mine, "--dry-run");
  assert.equal(l.git("log", "--format=%s"), "start");
  l.ok("apply", "c", "--branch", mine);
  assert.equal(l.git("log", "--format=%s"), "two\nstart");
  assert.equal(l.has("a"), "1\n", "no working file is written");
  assert.ok(!existsSync(join(l.src, "added")));
  assert.equal(l.git("diff", "--cached", "--name-only"), "keep", "what was staged stays");
  // Staged work on a path the commits change is not thrown away.
  l.edit("a", "3\n");
  inside(l.work, "commit", "-qm", "three", "a");
  l.put("a", "mine\n");
  l.git("add", "a");
  const refused = l.run("apply", "c", "--branch", mine);
  assert.equal(refused.status, 1);
  assert.match(refused.stderr, /staged for a/);
  assert.equal(l.git("log", "--format=%s"), "two\nstart");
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
