// The spellings `ovnfs` has for what `checkout` does under other names too.
// Build first: blood build -o checkout && node --test verbs.test.mjs
import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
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
  // The lock is of what is declared; `key_hash` follows the files.
  assert.equal(split.lock, alone.lock);
  l.put(".o2/ovnfs.yml", "cache:\n  dist:\n    rebuild: make other\n");
  assert.notEqual(plan().lock, split.lock);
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
  assert.equal(
    ask("share", { checkout: "c", kernel: true }).socket.endsWith("/shares/kernel/c.sock"),
    true,
  );

  // Work that no snapshot holds.
  writeFileSync(file("f", "d/a"), "three\n");
  assert.equal(code("rm", { checkout: "f" }, 1), "failed");
  ask("rm", { checkout: "f", force: true });
  assert.deepEqual(ask("prune", { dir: ".", dry_run: true }).removed, ["c"]);
  ask("drop", { snapshot: "1" });
  ask("prune", { dir: ".", force: true });

  // What is not there is said, not guessed at.
  for (const op of ["profile", "nonsense"]) assert.equal(code(op, {}, 2), "unsupported");
  assert.equal(code("new", { session: "x" }, 2), "bad_request");
  assert.equal(code("apply", { checkout: "c", atomic: 1 }, 2), "bad_request");
  assert.equal(code("diff", {}, 2), "bad_request");
  // A value that looks like an option stays a value.
  assert.equal(code("rm", { checkout: "--force" }, 1), "failed");

  ask("stop", {});
  assert.equal(l.run("serve", "status").status, 1);
});

test("plan's lock is the hash ovnfs makes of the same rules, caches and env", (t) => {
  const l = lab(t, {
    ".gitignore": "web/out/\n",
    a: "a\n",
    ".o2/ovnfs.yml": [
      "# comment",
      "rules: |",
      "  local notes/*  # mine",
      "",
      "  cache web/out",
      "cache:",
      "  web/out:",
      "    rebuild: make <all> && true",
      "    key: [a]",
      "env:",
      "  image: project-image",
      "",
    ].join("\n"),
  });
  const home = join(l.root, "home");
  mkdirSync(join(home, ".o2"), { recursive: true });
  writeFileSync(
    join(home, ".o2/ovnfs.yml"),
    "rules: |\n  hidden private\nenv:\n  image: mine\n  setup:\n    - one\n",
  );
  const rule = (cls, origin, text) => ({ class: cls, origin, text });
  const builtin = [
    ["hidden", ".DS_Store | ._* | Thumbs.db | desktop.ini"],
    ["local", "secret"],
    ["hidden", "!tracked & (venvdir | dir & (.venv | .tox | .nox))"],
    [
      "cache",
      "cachedir | dir & (node_modules | __pycache__ | .next | .nuxt | .turbo | .gradle | .pytest_cache | .mypy_cache | .ruff_cache)",
    ],
    ["cache", "ignored & dir"],
    ["local", "ignored"],
    ["local", "size > 100MB"],
    ["source", "*"],
  ].map(([cls, text], i) => rule(cls, `builtin:${i + 1}`, text));
  // Keys in order, as ovnfs has them, and `<`, `>`, `&` escaped as Go does.
  const lock = {
    cache: { "web/out": { key: ["a"], rebuild: "make <all> && true" } },
    env: { image: "project-image", setup: ["one"] },
    files: [".o2/ovnfs.yml", "~/.o2/ovnfs.yml"],
    rules: [
      rule("hidden", "flag", "tmp"),
      rule("local", ".o2/ovnfs.yml:3", "notes/*"),
      rule("cache", ".o2/ovnfs.yml:5", "web/out"),
      rule("hidden", "~/.o2/ovnfs.yml:2", "private"),
      ...builtin,
    ],
  };
  const escaped = JSON.stringify(lock).replace(
    /[<>&]/g,
    (c) => `\\u00${c.charCodeAt(0).toString(16)}`,
  );
  const want = `sha256:${createHash("sha256").update(escaped).digest("hex")}`;
  const r = spawnSync(BIN, ["--json", "plan", ".", "--rule", "hidden tmp"], {
    cwd: l.src,
    encoding: "utf8",
    env: { ...l.env, HOME: home },
  });
  assert.equal(r.status, 0, r.stderr);
  assert.equal(JSON.parse(r.stdout).lock, want);
});

/** A checkout from the commit, with a way to commit in it. */
function forLanding(t, files) {
  const l = lab(t, files);
  l.ok("new", ".", "--name", "c", "--rev", "HEAD", "--copy");
  const at = (p) => join(l.root, "work/c", p);
  const commit = (path, text) => {
    writeFileSync(at(path), text);
    const git = (...a) =>
      execFileSync("git", ["-c", "user.name=a", "-c", "user.email=a@x", ...a], { cwd: at("") });
    git("add", "-A");
    git("commit", "-qm", `write ${path}`);
  };
  return { l, at, commit, head: () => l.git("rev-parse", "HEAD") };
}

test("land moves the checked out branch and leaves the folder's own edits", (t) => {
  const { l, commit, head } = forLanding(t, { a: "1\n2\n3\n4\n5\n", b: "b\n", keep: "k\n" });
  assert.match(l.run("land", "c").stderr, /nothing to land/);
  commit("a", "one\n2\n3\n4\n5\n");
  commit("new", "n\n");
  // Not committed, not staged, on a path the commits change too.
  l.put("a", "1\n2\n3\n4\nfive\n");
  l.put("keep", "mine\n");
  const old = head();
  assert.match(l.ok("land", "c", "--dry-run"), /M\ta\nA\tnew\nmain|M\ta\nA\tnew\nmaster/);
  assert.equal(head(), old);
  assert.equal(l.has("a"), "1\n2\n3\n4\nfive\n");
  const done = JSON.parse(l.ok("--json", "land", "c"));
  assert.equal(done.old, old);
  assert.equal(done.commit, head());
  assert.equal(l.git("log", "--format=%s", `${old}..HEAD`), "write new\nwrite a");
  assert.equal(l.has("a"), "one\n2\n3\n4\nfive\n");
  assert.equal(l.has("new"), "n\n");
  // What was mine is still uncommitted, and nothing else looks changed.
  assert.equal(l.git("status", "--porcelain"), " M a\n M keep");
  assert.match(l.run("land", "c").stderr, /nothing to land/);
});

test("land refuses before writing, unless told how to go on", (t) => {
  const { l, at, commit, head } = forLanding(t, { a: "a\n", b: "b\n" });
  commit("a", "theirs\n");
  const refused = (why, ...more) => {
    const [before, files] = [head(), l.state()];
    const r = l.run("land", "c", ...more);
    assert.equal(r.status, 1, r.stdout);
    assert.match(r.stderr, why);
    assert.equal(head(), before);
    assert.deepEqual(l.state(), files);
  };
  l.put("a", "staged\n");
  l.git("add", "a");
  refused(/staged changes/);
  l.git("reset", "-q");
  l.put("a", "a\n");

  writeFileSync(at("b"), "loose\n");
  refused(/uncommitted changes in the checkout/);
  assert.equal(JSON.parse(l.ok("--json", "land", "c", "--skip-dirty", "--dry-run")).left, 1);
  writeFileSync(at("b"), "b\n");

  l.git("checkout", "-q", "--detach");
  refused(/no branch checked out/);
  l.git("checkout", "-q", "-");

  l.put("other", "o\n");
  l.git("add", "other");
  l.git("commit", "-qm", "the folder moves on");
  refused(/has moved on/);
  const done = JSON.parse(l.ok("--json", "land", "c", "--rebase"));
  assert.ok(done.replayed_from);
  assert.equal(l.git("log", "--format=%s %an", "-1"), "write a a");
  assert.equal(l.has("a"), "theirs\n");
  assert.equal(l.has("other"), "o\n");
});

test("land writes conflict markers when asked, and keeps the branch", (t) => {
  const { l, commit, head } = forLanding(t, { a: "a\n" });
  commit("a", "theirs\n");
  l.put("a", "mine\n");
  const old = head();
  const r = l.run("land", "c");
  assert.equal(r.status, 1);
  assert.match(r.stdout, /both sides changed a/);
  assert.equal(l.has("a"), "mine\n");
  assert.equal(l.run("land", "c", "--markers").status, 1);
  assert.match(l.has("a"), /^<<<<<<< [\s\S]*mine[\s\S]*theirs/);
  assert.equal(head(), old);
});

test("ctl lands, counts, and runs and follows with one JSON object a line", async (t) => {
  const { l, commit, head } = forLanding(t, { a: "a\n" });
  const lines = (r) => r.stdout.split("\n").filter(Boolean).map(JSON.parse);
  const follow = spawn(BIN, ["ctl", "subscribe"], { cwd: l.src, env: l.env });
  l.cleanup.push(() => follow.kill("SIGKILL"));
  let seen = "";
  follow.stdout.on("data", (d) => (seen += d));
  // Ready once it sees something.
  for (let i = 0; i < 100 && !seen; i++) {
    l.ok("snap", "c");
    await new Promise((r) => setTimeout(r, 100));
  }

  commit("a", "landed\n");
  const landed = lines(l.run("ctl", "land", '{"checkout":"c"}'))[0];
  assert.equal(landed.ok.commit, head());
  for (let i = 0; i < 100 && !seen.includes('"land"'); i++)
    await new Promise((r) => setTimeout(r, 100));
  assert.ok(
    seen
      .split("\n")
      .filter(Boolean)
      .map(JSON.parse)
      .some((e) => e.event === "land" && e.checkout === "c"),
    seen,
  );

  const stats = lines(l.run("ctl", "stats", '{"since_s":600}'))[0].ok;
  assert.equal(stats.since_s, 600);
  assert.equal(stats.checkouts, 1);
  assert.equal(stats.events.find((e) => e.event === "land").count, 1);

  const run = l.run(
    "ctl",
    "run",
    JSON.stringify({ dir: ".", copy: true, command: ["sh", "-c", "cat a; echo no >&2; exit 3"] }),
  );
  assert.equal(run.status, 3, run.stdout);
  const told = lines(run);
  const all = (name) => told.map((x) => x.stream?.[name] ?? "").join("");
  assert.equal(all("stdout"), "landed\n");
  assert.match(all("stderr"), /no\n/);
  assert.deepEqual(told.at(-1), { id: 1, ok: { exit: 3 } });
  assert.equal(lines(l.run("ctl", "run", "{}"))[0].error.code, "bad_request");
});
