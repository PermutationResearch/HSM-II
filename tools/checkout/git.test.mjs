// What a checkout has of its folder's Git repository.
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { lab } from "./lab.mjs";

function homed(t, files) {
  const l = lab(t, files);
  l.in = (dir, ...a) =>
    execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@t", ...a], {
      cwd: dir,
      env: l.env,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
    }).trimEnd();
  return l;
}

test("each checkout is a remote of the folder's repository while it lives", (t) => {
  const l = homed(t, { a: "1\n" });
  l.ok("new", ".", "--name", "c", "--copy");
  writeFileSync(join(l.work, "a"), "2\n");
  l.in(l.work, "commit", "-qam", "in the checkout");
  l.git("fetch", "-q", "ovnfs/c");
  assert.equal(l.git("log", "-1", "--format=%s", "ovnfs/c/HEAD"), "in the checkout");
  assert.equal(l.in(l.work, "config", "ovnfs.checkout"), "c");
  assert.equal(l.in(l.work, "config", "ovnfs.source"), l.src);
  l.ok("fork", "c", "--name", "d");
  assert.equal(l.in(join(l.root, "work/d"), "config", "ovnfs.checkout"), "d");
  assert.match(l.git("remote"), /ovnfs\/c\novnfs\/d/);
  // A commit only the remote of the checkout has is not kept by it.
  l.ok("config", "set", "rm_guard", "commits");
  assert.match(l.run("rm", "c").stderr, /commit\(s\) that nothing else keeps/);
  l.ok("rm", "c", "--force");
  l.ok("rm", "d", "--force");
  assert.equal(l.git("remote"), "");
  assert.equal(l.git("for-each-ref", "refs/remotes/ovnfs"), "");
  l.ok("config", "set", "git_remotes", "false");
  l.ok("new", ".", "--name", "e", "--copy");
  assert.equal(l.git("remote"), "");
});

test("the folder's hooks run in a checkout only where asked for", (t) => {
  const l = homed(t, { a: "1\n" });
  l.put(".git/hooks/pre-commit", '#!/bin/sh\necho ran >>"$HOME/hooks"\n');
  chmodSync(join(l.src, ".git/hooks/pre-commit"), 0o755);
  const commit = (name) => {
    writeFileSync(join(l.root, "work", name, "a"), `${name}\n`);
    l.in(join(l.root, "work", name), "commit", "-qam", name);
  };
  l.ok("new", ".", "--name", "off", "--copy");
  commit("off");
  assert.ok(!existsSync(join(l.home, "hooks")));
  l.ok("config", "set", "git_hooks", "true");
  l.ok("new", ".", "--name", "on", "--copy");
  commit("on");
  assert.equal(readFileSync(join(l.home, "hooks"), "utf8"), "ran\n");
});

const hasJj = spawnSync("jj", ["--version"]).status === 0;

test("a checkout of a jj repository has a workspace of its own", { skip: !hasJj }, (t) => {
  const l = homed(t, { a: "1\n" });
  const jj = (dir, ...a) =>
    execFileSync("jj", ["--color", "never", ...a], { cwd: dir, env: l.env, encoding: "utf8" });
  jj(l.src, "git", "init", "--colocate");
  l.ok("new", ".", "--name", "c", "--copy");
  writeFileSync(join(l.work, "a"), "2\n");
  assert.match(jj(l.work, "status"), /M a/);
  assert.match(jj(l.work, "workspace", "root"), /work\/c\s*$/);
  assert.match(jj(l.src, "workspace", "list"), /^c: /m);
  assert.equal(l.ok("diff", "c"), "M\ta", "its own files are not changes");
  l.ok("fork", "c", "--name", "d");
  assert.match(jj(l.src, "workspace", "list"), /^d: /m);
  l.ok("rm", "c", "--force");
  l.ok("rm", "d", "--force");
  assert.doesNotMatch(jj(l.src, "workspace", "list"), /^[cd]: /m);
});

for (const [how, more] of [
  ["a copy", ["--copy"]],
  ["a mounted checkout", []],
])
  test(`a submodule comes with its files and a git directory of its own, in ${how}`, (t) => {
    const l = lab(t, { a: "one\n" });
    const lib = join(l.root, "lib");
    mkdirSync(lib);
    const git = (at, ...args) =>
      execFileSync("git", ["-C", at, "-c", "user.name=t", "-c", "user.email=t@t", ...args], {
        encoding: "utf8",
      }).trim();
    git(lib, "init", "-q");
    writeFileSync(join(lib, "l"), "library\n");
    writeFileSync(join(lib, ".env"), "secret\n");
    git(lib, "add", "l");
    git(lib, "commit", "-qm", "lib");
    git(l.src, "-c", "protocol.file.allow=always", "submodule", "add", "-q", lib, "sub");
    git(l.src, "commit", "-qm", "sub");
    writeFileSync(join(l.src, "sub/.env"), "secret\n");
    const theirs = git(join(l.src, "sub"), "rev-parse", "HEAD");

    l.ok("new", ".", "--name", "c", ...more);
    const sub = join(l.work, "sub");
    assert.equal(readFileSync(join(sub, "l"), "utf8"), "library\n");
    assert.ok(!existsSync(join(sub, ".env")), "a secret was copied");
    assert.equal(git(sub, "status", "--porcelain"), "");
    assert.ok(git(sub, "rev-parse", "--absolute-git-dir").startsWith(`${l.work}/.git/modules/`));
    assert.equal(l.ok("diff", "c"), "");

    // Work inside is kept from `rm`, and never reaches the folder's repository.
    writeFileSync(join(sub, "l"), "changed\n");
    assert.match(l.run("diff", "c").stderr, /sub: changed inside/);
    assert.match(l.run("rm", "c").stderr, /work in the repository inside at sub/);
    git(sub, "commit", "-qam", "inside");
    assert.equal(git(join(l.src, "sub"), "rev-parse", "HEAD"), theirs);
    assert.equal(readFileSync(join(l.src, "sub/l"), "utf8"), "library\n");
    assert.match(l.run("rm", "c").stderr, /work in the repository inside at sub/);
    l.ok("rm", "--force", "c");
  });

test("a repository inside the folder comes with its git directory too", (t) => {
  const l = lab(t, { a: "one\n" });
  const own = join(l.src, "own");
  mkdirSync(own);
  const git = (...args) =>
    execFileSync("git", ["-C", own, "-c", "user.name=t", "-c", "user.email=t@t", ...args], {
      encoding: "utf8",
    }).trim();
  git("init", "-q");
  writeFileSync(join(own, "o"), "mine\n");
  git("add", "o");
  git("commit", "-qm", "own");
  l.ok("new", ".", "--name", "c", "--copy");
  assert.equal(readFileSync(join(l.work, "own/o"), "utf8"), "mine\n");
  l.ok("rm", "c");
});

test("ordinary new preserves HEAD, staged work, dirty files and commit isolation", (t) => {
  const l = homed(t, { a: "base\n", b: "base\n" });
  l.git("switch", "-qc", "work/feature");
  l.git("tag", "first");
  l.put("a", "staged\n");
  l.git("add", "a");
  l.put("a", "pending\n");
  const head = l.git("rev-parse", "HEAD");
  l.ok("new", ".", "--name", "c");
  assert.equal(l.in(l.work, "branch", "--show-current"), "work/feature");
  assert.equal(l.in(l.work, "rev-parse", "first"), head);
  assert.equal(l.in(l.work, "show", ":a"), "staged");
  assert.equal(readFileSync(join(l.work, "a"), "utf8"), "pending\n");
  l.in(l.work, "commit", "-qam", "private");
  assert.equal(l.git("rev-parse", "HEAD"), head);
  l.git("fetch", "-q", "ovnfs/c");
  assert.equal(l.git("log", "-1", "--format=%s", "ovnfs/c/HEAD"), "private");
  l.edit("b", "updated\n");
  l.ok("apply", "c");
  assert.equal(l.has("b"), "updated\n");
  assert.equal(l.git("show", ":a"), "staged");
  l.ok("rm", "c", "--force");
});

test("ordinary new keeps detached HEAD detached", (t) => {
  const l = homed(t, { a: "a" });
  l.git("switch", "--detach", "-q");
  l.ok("new", ".", "--name", "c");
  assert.equal(l.in(l.work, "branch", "--show-current"), "");
  assert.equal(l.in(l.work, "rev-parse", "HEAD"), l.git("rev-parse", "HEAD"));
});

test("branch and remote configuration survives quoting and password removal", (t) => {
  const l = homed(t, { a: "base\n" });
  l.git("config", "remote.team.a.url", "https://demo:placeholder@example.invalid/project");
  l.git("config", "branch.work.topic.description", 'two "quotes" # and a backslash \\');
  l.ok("new", ".", "--name", "c");
  assert.equal(l.in(l.work, "config", "remote.team.a.url"), "https://example.invalid/project");
  assert.equal(
    l.in(l.work, "config", "branch.work.topic.description"),
    'two "quotes" # and a backslash \\',
  );
});
