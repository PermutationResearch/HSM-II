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

test("ctl answers the admin requests of ovnfs, one by one", (t) => {
  const l = lab(t, { "d/a": "one\n", ".gitignore": "out/\n" });
  const ask = (op, args, status = 0) => {
    const r = l.run("ctl", op, JSON.stringify(args));
    assert.equal(r.status, status, `${op}: ${r.stdout}${r.stderr}`);
    const reply = JSON.parse(r.stdout);
    assert.equal(reply.id, 1);
    return status === 0 ? reply.ok : reply.error;
  };
  const code = (op, args, status) => ask(op, args, status).code;
  const file = (name, path) => join(l.root, "work", name, path);

  assert.equal(ask("start", {}).port > 0, true);
  assert.equal(ask("status", {}).port > 0, true);
  const first = ask("status", {}).pid;
  assert.notEqual(ask("restart", {}).pid, first);
  assert.match(ask("version", {}).version, /^\d/);

  assert.equal(ask("new", { dir: ".", name: "c", take: [] }).checkout.name, "c");
  writeFileSync(file("c", "d/a"), "two\n");
  assert.equal(ask("snap", { checkout: "c", label: "first", wait: true }).id, 1);
  assert.equal(ask("fork", { checkout: "c", name: "f" }).checkout.name, "f");
  assert.equal(ask("diff", { checkout: "c" }).changes[0].path, "d/a");
  assert.match(ask("diff", { checkout: "c", patch: true }).patch, /^\+two$/m);
  assert.deepEqual(ask("diff", { checkout: "c", from: "1" }).changes, []);
  assert.deepEqual(
    ask("ls", { no_diff: true }).checkouts.map((c) => c.name),
    [],
  );
  assert.equal(ask("explain", { checkout: "c", path: "d/a" }).class, "source");
  assert.ok(ask("plan", { checkout: "c", on: "peer" }).lock);
  assert.equal(ask("grep", { checkout: "c", pattern: "two" }).matches[0].path, "d/a");
  assert.match(JSON.stringify(ask("glob", { dir: ".", pattern: "d/*", type: "file" })), /d\/a/);
  assert.equal(ask("apply", { checkout: "c", dry_run: true }).dry_run, true);
  assert.equal(ask("apply", { checkout: "c", atomic: true }).applied[0].path, "d/a");
  assert.equal(l.has("d/a"), "two\n");

  // Work that no snapshot holds.
  writeFileSync(file("f", "d/a"), "three\n");
  assert.equal(code("rm", { checkout: "f" }, 1), "failed");
  ask("rm", { checkout: "f", force: true });
  assert.deepEqual(ask("prune", { dir: ".", dry_run: true }).removed, ["c"]);
  ask("drop", { snapshot: "1" });
  ask("prune", { dir: ".", force: true });

  // What is not there is said, not guessed at.
  for (const op of ["profile", "stats", "land", "subscribe", "run", "nonsense"])
    assert.equal(code(op, {}, 2), "unsupported");
  assert.equal(code("new", { session: "x" }, 2), "bad_request");
  assert.equal(code("apply", { checkout: "c", atomic: false }, 2), "bad_request");
  assert.equal(code("share", { checkout: "c", kernel: true }, 2), "bad_request");
  assert.equal(code("diff", {}, 2), "bad_request");
  // A value that looks like an option stays a value.
  assert.equal(code("rm", { checkout: "--force" }, 1), "failed");

  ask("stop", {});
  assert.equal(l.run("serve", "status").status, 1);
});
