// Machines that stay. Starts real ones; see cli.test.mjs for how to run it.
import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import {
  appendFileSync,
  chmodSync,
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join, resolve } from "node:path";
import test, { after } from "node:test";
import { setTimeout as pause } from "node:timers/promises";

const here = import.meta.dirname;
const BIN = process.env.MICROVM_BIN ?? resolve(here, "microvm");
const KERNEL = process.env.MICROVM_KERNEL ?? join(homedir(), ".local/share/microvm/kernel");
const kit = mkdtempSync(join(tmpdir(), "microvm-kit-"));
after(() => rmSync(kit, { recursive: true, force: true }));
execFileSync(join(here, "build-native.sh"), [join(here, "native/probe.c"), join(kit, "probe")]);

function box(t) {
  // Short, as the path of a socket may have 104 characters.
  const top = mkdtempSync(join(process.env.MICROVM_TEST_DIR ?? "/tmp", "mv-"));
  const env = { ...process.env, MICROVM_HOME: join(top, "home"), MICROVM_KERNEL: KERNEL };
  const folder = (name) => {
    const dir = join(top, name);
    mkdirSync(dir);
    cpSync(join(kit, "probe"), join(dir, "probe"));
    chmodSync(join(dir, "probe"), 0o755);
    writeFileSync(join(dir, "note"), `${name}\n`);
    return dir;
  };
  const vm = (...args) => {
    const r = spawnSync(BIN, args, { env, maxBuffer: 1e8, timeout: 120_000 });
    return { code: r.status, out: r.stdout.toString(), err: r.stderr.toString() };
  };
  const ok = (...args) => {
    const r = vm(...args);
    assert.equal(r.code, 0, `${args.join(" ")}: ${r.err}`);
    return r.out;
  };
  const probe = (name, ...words) => ok("exec", name, "--", "/work/probe", ...words);
  const list = () => JSON.parse(ok("list", "--json"));
  t.after(() => {
    for (const m of list()) if (m.state !== "snapshot") vm("stop", m.name);
    rmSync(top, { recursive: true, force: true });
  });
  return { top, env, folder, vm, ok, probe, list };
}

test("commands share a machine, and what one leaves running goes on", (t) => {
  const b = box(t);
  b.ok("start", "one", "--dir", b.folder("w"));
  const r = b.vm("exec", "one", "--", "/work/probe", "both");
  assert.deepEqual([r.code, r.out, r.err], [3, "out\n", "err\n"]);
  assert.equal(b.vm("exec", "one", "--", "/work/none").code, 127);
  b.probe("one", "write", "/tmp/kept");
  assert.equal(b.probe("one", "read", "/tmp/kept"), "from the guest\n");
  b.probe("one", "count", "/tmp/n");
  const first = Number(b.probe("one", "read", "/tmp/n"));
  assert.ok(Number(b.probe("one", "read", "/tmp/n")) > first);
  assert.equal(b.vm("exec", "one", "--", "/work/probe", "user").code, 0);
  assert.equal(b.vm("exec", "one", "--", "/work/probe", "root").code, 0);
  b.ok("stop", "one");
  assert.deepEqual(b.list(), []);
});

test("much output arrives whole", (t) => {
  const b = box(t);
  b.ok("start", "one", "--dir", b.folder("w"));
  const out = b.probe("one", "much");
  assert.equal(out.length, 20 << 20);
  for (const i of [0, 1, 4096, 12_345_678, out.length - 1])
    assert.equal(out.charCodeAt(i), 97 + ((((i / 4096) | 0) + (i % 4096)) % 23), `character ${i}`);
});

test("a paused machine uses no memory and goes on where it was, with the time of day", async (t) => {
  const b = box(t);
  b.ok("start", "one", "--dir", b.folder("w"));
  b.probe("one", "count", "/tmp/n");
  const before = Number(b.probe("one", "read", "/tmp/n"));
  b.ok("pause", "one");
  assert.equal(b.list()[0].state, "paused");
  assert.equal(spawnSync("pgrep", ["-f", `${BIN} hold one`]).status, 1);
  b.ok("pause", "one"); // it is already
  await pause(4000);
  // Nobody has to resume it by hand.
  const later = Number(b.probe("one", "read", "/tmp/n"));
  assert.ok(later >= before && later < before + 150, `${before} then ${later}`);
  assert.ok(Math.abs(Number(b.probe("one", "time")) - Date.now() / 1000) < 3);
  assert.equal(b.probe("one", "read", "/work/note"), "w\n");
  b.ok("pause", "one");
  b.ok("resume", "one");
  assert.equal(b.list()[0].state, "running");
});

test("copies of a snapshot start with its programs and files, and go their own way", (t) => {
  const b = box(t);
  const w = b.folder("w"),
    other = b.folder("other");
  b.ok("start", "one", "--dir", w, "--rw");
  b.probe("one", "write", "/tmp/set-up");
  b.probe("one", "count", "/tmp/n");
  b.ok("snapshot", "one", "ready");
  assert.match(b.vm("snapshot", "one", "ready").err, /a snapshot ready already/);
  b.ok("start", "two", "--from", "ready");
  b.ok("start", "three", "--from", "ready", "--dir", other);
  for (const m of ["one", "two", "three"])
    assert.equal(b.probe(m, "read", "/tmp/set-up"), "from the guest\n");
  assert.equal(b.probe("two", "read", "/work/note"), "w\n");
  assert.equal(b.probe("three", "read", "/work/note"), "other\n");
  b.probe("two", "write", "/tmp/mine");
  assert.equal(b.vm("exec", "three", "--", "/work/probe", "read", "/tmp/mine").code, 1);
  // Random numbers must not repeat between copies.
  const numbers = ["one", "two", "three"].map((m) => b.probe(m, "random"));
  assert.equal(new Set(numbers).size, 3);
  // Leave to write is not copied.
  assert.equal(b.vm("exec", "two", "--", "/work/probe", "write", "/work/new").code, 1);
  assert.equal(existsSync(join(w, "new")), false);
  // One command in a copy that is thrown away.
  const run = b.vm("run", "--from", "ready", "--", "/work/probe", "read", "/tmp/set-up");
  assert.deepEqual([run.code, run.out], [0, "from the guest\n"], run.err);
  assert.equal(b.vm("run", "--from", "ready", "--", "/work/probe", "seven").code, 7);
  b.ok("forget", "ready");
  assert.equal(b.probe("two", "read", "/work/note"), "w\n");
  assert.deepEqual(
    b.list().map((m) => [m.name, m.state, m.from]),
    [
      ["one", "running", ""],
      ["three", "running", "ready"],
      ["two", "running", "ready"],
    ],
  );
});

test("a machine that is reading its folder can be saved and goes on", (t) => {
  const b = box(t);
  b.ok("start", "one", "--dir", b.folder("w"));
  b.probe("one", "busy", "/work/probe");
  for (let i = 0; i < 5; i++) {
    b.ok("pause", "one");
    assert.equal(b.probe("one", "read", "/work/note"), "w\n");
  }
  b.ok("snapshot", "one", "ready");
  b.ok("start", "two", "--from", "ready");
  assert.equal(b.probe("two", "read", "/work/note"), "w\n");
});

test("one command at a time; it stops when its time is up or nobody waits for it", async (t) => {
  const b = box(t);
  b.ok("start", "one", "--dir", b.folder("w"));
  const late = b.vm("exec", "one", "--seconds", "1", "--", "/work/probe", "sleep");
  assert.equal(late.code, 124);
  assert.match(late.err, /stopped after 1 seconds/);
  assert.equal(b.probe("one", "words", "again"), "again\n");

  const long = spawn(BIN, ["exec", "one", "--", "/work/probe", "sleep"], { env: b.env });
  await pause(1000);
  for (const args of [
    ["exec", "one", "--", "/work/probe", "seven"],
    ["pause", "one"],
    ["snapshot", "one", "s"],
  ])
    assert.match(b.vm(...args).err, /a command is running in one/);
  assert.equal(b.list()[0].state, "busy");
  long.kill();
  await pause(500);
  assert.equal(b.probe("one", "words", "free"), "free\n");
  // Stopping does not wait for the command.
  const last = spawn(BIN, ["exec", "one", "--", "/work/probe", "sleep"], { env: b.env });
  const ended = new Promise((done) => last.on("exit", done));
  await pause(1000);
  b.ok("stop", "one");
  assert.equal(await ended, 125);
});

const mke2fs = [
  "/opt/homebrew/opt/e2fsprogs/sbin/mke2fs",
  "/usr/local/opt/e2fsprogs/sbin/mke2fs",
].find(existsSync);
test(
  "a saved machine does not go on with a disk that has changed",
  { skip: !mke2fs && "needs mke2fs (brew install e2fsprogs)" },
  (t) => {
    const b = box(t);
    const root = join(b.top, "root"),
      disk = join(b.top, "disk.ext4");
    mkdirSync(join(root, "opt"), { recursive: true });
    writeFileSync(join(root, "opt/note"), "on the disk\n");
    execFileSync(mke2fs, ["-q", "-t", "ext4", "-d", root, "-E", "root_owner=0:0", disk, "16M"], {
      stdio: "pipe",
    });
    const w = b.folder("w");
    b.ok("start", "one", "--dir", w, "--disk", disk);
    assert.equal(b.probe("one", "read", "/opt/note"), "on the disk\n");
    b.ok("snapshot", "one", "ready");
    b.ok("pause", "one");
    assert.equal(b.probe("one", "read", "/opt/note"), "on the disk\n");
    b.ok("start", "two", "--from", "ready");
    assert.equal(b.probe("two", "read", "/opt/note"), "on the disk\n");
    b.ok("pause", "one");
    appendFileSync(disk, "x");
    assert.match(b.vm("resume", "one").err, /disk.ext4 has changed/);
    assert.match(b.vm("start", "three", "--from", "ready").err, /disk.ext4 has changed/);
    assert.deepEqual(
      b.list().map((m) => [m.name, m.state]),
      [
        ["one", "paused"],
        ["two", "running"],
        ["ready", "snapshot"],
      ],
    );
  },
);

test("what cannot be is refused, and leaves nothing behind", (t) => {
  const b = box(t);
  const w = b.folder("w");
  const no = (pattern, ...args) => {
    const r = b.vm(...args);
    assert.equal(r.code, 125, args.join(" "));
    assert.match(r.err, pattern);
  };
  no(/a name has/, "start", "../x", "--dir", w);
  no(/holds your home folder/, "start", "x", "--dir", homedir());
  no(/no snapshot none/, "start", "x", "--from", "none");
  no(/no machine x/, "exec", "x", "--", "y");
  no(/no machine x/, "stop", "x");
  no(/did not start/, "start", "x", "--dir", w, "--memory", "1");
  assert.deepEqual(b.list(), []);
  b.ok("start", "one", "--dir", w);
  no(/a machine one already/, "start", "one", "--dir", w);
  // A keeper that was killed, as by a restart of the Mac.
  spawnSync("pkill", ["-9", "-f", `${BIN} hold one`]);
  assert.equal(b.list()[0].state, "lost");
  no(/ended without being paused/, "exec", "one", "--", "y");
  b.ok("stop", "one");
  assert.equal(readFileSync(join(w, "note"), "utf8"), "w\n");
});
