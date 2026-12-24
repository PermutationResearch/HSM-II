// The spellings `ovnfs` has for what `checkout` does under other names too.
// Build first: blood build -o checkout && node --test verbs.test.mjs
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { once } from "node:events";
import { join } from "node:path";
import test from "node:test";
import { setTimeout as sleep } from "node:timers/promises";
import { BIN, lab } from "./lab.mjs";

test("snap --wait, diff CHECKOUT SNAPSHOT, and fork --name -m", (t) => {
  const l = lab(t, { a: "one\n" });
  l.ok("new", ".", "--name", "c", "--copy");
  writeFileSync(join(l.work, "a"), "two\n");
  assert.equal(l.ok("snap", "c", "--wait"), "1");
  writeFileSync(join(l.work, "b"), "new\n");
  assert.equal(l.ok("diff", "c", "1"), l.ok("diff", "c", "--since", "1"));
  assert.doesNotMatch(l.ok("diff", "c", "1"), /\ba$/m);
  assert.match(l.ok("fork", "c", "--name", "d", "-m", "before trying"), /^d  <-  c/);
  assert.match(l.ok("ls", "c"), /before trying/);
  assert.equal(readFileSync(join(l.work, "../d/b"), "utf8"), "new\n");
});

test("status, start, restart and stop speak for the server", (t) => {
  const l = lab(t, { a: "one\n" });
  l.cleanup.push(() => l.run("stop"));
  assert.equal(l.run("status").status, 1);
  assert.match(l.ok("start"), /serving on 127\.0\.0\.1:/);
  const first = JSON.parse(l.ok("--json", "status")).pid;
  l.ok("restart");
  assert.notEqual(JSON.parse(l.ok("--json", "status")).pid, first);
  l.ok("stop");
  assert.equal(l.run("status").status, 1);
});

test("plan splits what the upstream has, and says what the caches go by", (t) => {
  const l = lab(t, {
    a: "1\n",
    b: "2\n",
    "package-lock.json": "{}\n",
    ".gitignore": "node_modules/\ndist/\n",
    ".o2/ovnfs.yml": "cache:\n  ./dist:\n    rebuild: make dist\n    key:\n      - b\n",
  });
  l.put("node_modules/m/i.js", "m");
  l.put("dist/out", "o");
  const plan = () => JSON.parse(l.ok("--json", "plan"));
  const alone = plan();
  assert.equal(alone.upstream, null);
  assert.equal(alone.origin.files, 0);
  assert.equal(alone.here.files, alone.files);
  assert.match(l.ok("plan"), /there is no upstream/);

  l.git("clone", "-q", "--bare", l.src, join(l.root, "up.git"));
  l.git("remote", "add", "origin", join(l.root, "up.git"));
  l.git("fetch", "-q", "origin");
  l.git("branch", "-u", "origin/" + l.git("branch", "--show-current"));
  l.put("b", "changed\n");
  l.put("new", "n\n");
  const split = plan();
  assert.match(split.upstream, /^origin\//);
  assert.deepEqual(split.here.paths.sort(), ["b", "new"]);
  assert.equal(split.origin.files, split.files - 2);
  const cache = Object.fromEntries(split.cache.map((c) => [c.root, c]));
  assert.deepEqual(cache.node_modules.key, ["package-lock.json"]);
  assert.equal(cache.dist.rebuild, "make dist");
  // As ovnfs has it: the name, a zero byte, and the file's digest.
  const sha = (x) => createHash("sha256").update(x).digest("hex");
  assert.equal(cache.dist.key_hash, `sha256:${sha(`b\0${sha("changed\n")}\n`)}`);
  assert.notEqual(split.lock, alone.lock);
  assert.equal(plan().lock, split.lock);
});

test("applies from two checkouts of a folder take turns", async (t) => {
  const l = lab(t, { a: "a\n", b: "b\n" });
  for (const name of ["one", "two"]) l.ok("new", ".", "--name", name, "--copy");
  writeFileSync(join(l.root, "work/one/a"), "from one\n");
  writeFileSync(join(l.root, "work/two/b"), "from two\n");
  // Stands for an apply that is still at work.
  const holder = spawn("python3", [
    "-I",
    "-c",
    "import fcntl,sys\nf=open(sys.argv[1],'a')\nfcntl.flock(f,fcntl.LOCK_EX)\nprint('held',flush=True)\nsys.stdin.read()",
    join(l.root, "state/apply.lock"),
  ]);
  t.after(() => holder.stdin.end());
  await once(holder.stdout, "data");
  const applies = ["one", "two"].map((name) => {
    const child = spawn(BIN, ["apply", name], { cwd: l.src, env: l.env });
    return { child, done: once(child, "exit") };
  });
  await sleep(700);
  assert.deepEqual(
    applies.map((a) => a.child.exitCode),
    [null, null],
    "an apply did not wait for its turn",
  );
  assert.equal(l.has("a"), "a\n");
  holder.stdin.end();
  for (const { done } of applies) assert.equal((await done)[0], 0);
  assert.equal(l.has("a"), "from one\n");
  assert.equal(l.has("b"), "from two\n");
});

test("help lists the verbs, and says what one takes", (t) => {
  const l = lab(t, { a: "a\n" });
  const all = l.run("--help");
  assert.equal(all.status, 0, all.stderr);
  for (const verb of ["new", "apply", "serve", "ticket", "send", "mesh", "ctl"])
    assert.match(all.stdout, new RegExp(`^ +${verb}\\b`, "m"));
  assert.equal(l.ok("help"), all.stdout.trimEnd());
  const one = l.ok("help", "apply");
  assert.equal(one, l.ok("apply", "--help"));
  assert.match(one, /--dry-run/);
});
