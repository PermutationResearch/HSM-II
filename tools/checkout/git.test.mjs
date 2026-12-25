// What a checkout has of its folder's Git repository.
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { lab } from "./lab.mjs";

function homed(t, files) {
  const l = lab(t, files);
  l.home = join(l.root, "home");
  mkdirSync(l.home);
  l.env.HOME = l.home;
  delete l.env.XDG_CONFIG_HOME;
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
