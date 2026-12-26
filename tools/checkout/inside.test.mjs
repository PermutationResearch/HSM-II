// A new checkout asked for from inside one, and a server that stops answering.
// Needs a mount, so it runs on a Mac, or on Linux as root:
//   blood build -o checkout && node --test inside.test.mjs
import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { mkdirSync, readFileSync, symlinkSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { BIN, lab } from "./lab.mjs";

const FILES = { a: "hello\n", "d/b": "two\n" };

/** A mounted checkout `c`, and commands that may not take for ever. */
function mounted(t) {
  const l = lab(t, FILES);
  const opened = l.run("new", ".", "--name", "c", "--lazy");
  if (opened.status !== 0) {
    assert.match(opened.stderr, /mount/);
    t.skip("nothing can be mounted here");
    return;
  }
  l.from = (cwd, ...a) =>
    spawnSync(BIN, a, {
      cwd,
      env: l.env,
      encoding: "utf8",
      timeout: 30_000,
      killSignal: "SIGKILL",
    });
  l.of = (name, path) => readFileSync(join(l.root, "work", name, path), "utf8");
  return l;
}

test("new inside a mounted checkout forks it, from its top, a folder below and a link", (t) => {
  const l = mounted(t);
  if (!l) return;
  l.ok("new", ".", "--name", "other", "--lazy");
  l.edit("a", "changed in c\n");
  symlinkSync(join(l.work, "d"), join(l.root, "way-in"));
  const asks = [
    [l.work, ["new", "."]],
    [join(l.work, "d"), ["new"]],
    [l.root, ["new", join(l.root, "way-in")]],
  ];
  for (const [i, [cwd, words]] of asks.entries()) {
    const got = l.from(cwd, ...words, "--name", `fork${i}`);
    assert.equal(got.status, 0, `${got.signal ?? ""} ${got.stderr}`);
    assert.match(got.stdout, new RegExp(`fork${i} {2}<- {2}c`));
    assert.equal(l.of(`fork${i}`, "a"), "changed in c\n");
    assert.equal(l.of("other", "a"), "hello\n", "another checkout goes on answering");
  }
  // The fork is of the folder the first came from, not of the checkout.
  const listed = JSON.parse(l.ok("--json", "ls")).checkouts;
  assert.deepEqual([...new Set(listed.map((c) => c.source))], [l.src]);
  const given = l.from(l.work, "new", ".", "--with", "d");
  assert.equal(given.status, 2, given.stdout);
  assert.match(given.stderr, /is a fork of it/);
});

test("two forks asked for at once both arrive", async (t) => {
  const l = mounted(t);
  if (!l) return;
  const ends = await Promise.all(
    [0, 1].map(
      () =>
        new Promise((done) => {
          const child = spawn(BIN, ["new", "."], { cwd: l.work, env: l.env });
          const timer = setTimeout(() => child.kill("SIGKILL"), 60_000);
          let said = "";
          child.stderr.on("data", (d) => (said += d));
          child.on("close", (code) => (clearTimeout(timer), done([code, said])));
        }),
    ),
  );
  assert.deepEqual(
    ends.map(([code]) => code),
    [0, 0],
    ends.map(([, said]) => said).join(""),
  );
  assert.equal(JSON.parse(l.ok("--json", "ls")).checkouts.length, 3);
});

test("a revision made inside a checkout opens as a clean view of it", (t) => {
  const l = mounted(t);
  if (!l) return;
  const inside = (...a) =>
    execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.com", ...a], {
      cwd: l.work,
      encoding: "utf8",
    }).trim();
  l.edit("a", "committed in c\n");
  inside("commit", "-qam", "in c");
  l.edit("a", "not committed\n");
  const got = l.from(l.work, "new", ".", "--name", "view", "--rev", inside("rev-parse", "HEAD"));
  assert.equal(got.status, 0, `${got.signal ?? ""} ${got.stderr}`);
  assert.equal(l.of("view", "a"), "committed in c\n");
  assert.equal(JSON.parse(l.ok("--json", "source", "view")).source, l.src);
});

test("nothing is mounted inside a folder that a checkout reads", (t) => {
  const l = mounted(t);
  if (!l) return;
  mkdirSync(join(l.src, "sub"));
  const got = l.from(l.src, "mount", "c", join(l.src, "sub"));
  assert.equal(got.status, 1, got.stdout);
  assert.match(got.stderr, /is inside .* which c reads/);
});

test("a server that stops answering is ended, and another takes its mounts", (t) => {
  const l = mounted(t);
  if (!l) return;
  l.env.CHECKOUTS_STUCK_SECONDS = "3";
  const before = JSON.parse(l.ok("--json", "serve", "status")).pid;
  process.kill(before, "SIGSTOP");
  l.cleanup.push(() => spawnSync("kill", ["-CONT", `${before}`]));
  const got = l.from(l.src, "ls");
  assert.equal(got.status, 0, `${got.signal ?? ""} ${got.stderr}`);
  assert.notEqual(JSON.parse(l.ok("--json", "serve", "status")).pid, before);
  assert.equal(readFileSync(join(l.work, "a"), "utf8"), "hello\n");
  writeFileSync(join(l.work, "a"), "still writable\n");
});
