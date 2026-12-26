// Machines that stay. Starts real ones; see cli.test.mjs for how to run it.
import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import {
  appendFileSync,
  chmodSync,
  constants,
  cpSync,
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readlinkSync,
  realpathSync,
  renameSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { connect } from "node:net";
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
  execFileSync("sleep", ["0.2"]);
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
  // Twice from the same memory: the second time has other random numbers.
  b.ok("pause", "one");
  const saved = join(b.env.MICROVM_HOME, "machines", "one");
  cpSync(saved, `${saved}.kept`, {
    recursive: true,
    preserveTimestamps: true,
    mode: constants.COPYFILE_FICLONE,
    filter: (path) => !lstatSync(path).isSocket(),
  });
  const first = b.probe("one", "random");
  b.ok("pause", "one");
  rmSync(saved, { recursive: true });
  renameSync(`${saved}.kept`, saved);
  assert.notEqual(b.probe("one", "random"), first);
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

test("several commands run at once; one stops when its time is up or nobody waits for it", async (t) => {
  const b = box(t);
  b.ok("start", "one", "--dir", b.folder("w"));
  const late = b.vm("exec", "one", "--seconds", "1", "--", "/work/probe", "sleep");
  assert.equal(late.code, 124);
  assert.match(late.err, /stopped after 1 seconds/);
  const long = spawn(BIN, ["exec", "one", "--", "/work/probe", "sleep"], { env: b.env });
  await pause(1000);
  assert.equal(b.probe("one", "words", "beside"), "beside\n");
  assert.equal(b.list()[0].commands, 1);
  for (const args of [
    ["pause", "one"],
    ["snapshot", "one", "s"],
  ])
    assert.match(b.vm(...args).err, /someone waits for a command in one/);
  long.kill();
  await pause(1000);
  assert.equal(b.list()[0].commands, 0);
  // Stopping does not wait for the command.
  const last = spawn(BIN, ["exec", "one", "--", "/work/probe", "sleep"], { env: b.env });
  const ended = new Promise((done) => last.on("exit", done));
  await pause(1000);
  b.ok("stop", "one");
  assert.equal(await ended, 125);
});

test("a slow reader does not hold up the others, and gets everything", async (t) => {
  const b = box(t);
  b.ok("start", "one", "--dir", b.folder("w"));
  const slow = spawn(BIN, ["exec", "one", "--", "/work/probe", "much"], { env: b.env });
  await pause(1500); // nobody reads yet
  assert.equal(b.probe("one", "words", "quick"), "quick\n");
  let size = 0;
  slow.stdout.on("data", (d) => (size += d.length));
  assert.equal(await new Promise((done) => slow.on("close", done)), 0);
  assert.equal(size, 20 << 20);
});

test("commands that nobody waits for: list, output, exit code, stop, and through a pause", (t) => {
  const b = box(t);
  b.ok("start", "one", "--dir", b.folder("w"));
  assert.equal(b.ok("exec", "one", "--detach", "--", "/work/probe", "sleep"), "1\n");
  assert.equal(b.ok("exec", "one", "--detach", "--", "/work/probe", "both"), "2\n");
  const two = b.vm("logs", "one", "2", "--follow");
  assert.deepEqual([two.code, two.out], [3, "out\nerr\n"]);
  b.ok("pause", "one");
  b.ok("resume", "one");
  const jobs = () =>
    JSON.parse(b.ok("ps", "one", "--json")).map((j) => [j.id, j.what, j.over, j.code]);
  assert.deepEqual(jobs(), [
    [1, "/work/probe sleep", false, 0],
    [2, "/work/probe both", true, 3],
  ]);
  b.ok("kill", "one", "1");
  assert.equal(b.vm("logs", "one", "1", "--follow").code, 143);
  assert.match(b.vm("logs", "one", "9").err, /no command 9/);
});

test("input, variables, the folder and the user can be chosen", (t) => {
  const b = box(t);
  b.ok("start", "one", "--dir", b.folder("w"));
  const big = Buffer.alloc(5 << 20, "0123456789abcdef\n");
  const r = spawnSync(BIN, ["exec", "one", "--input", "--", "/work/probe", "cat"], {
    env: b.env,
    input: big,
    maxBuffer: 1e8,
  });
  assert.equal(r.status, 0);
  assert.ok(big.equals(r.stdout), `${r.stdout.length} of ${big.length}`);
  // Without --input there is none, so nothing waits.
  assert.equal(b.probe("one", "cat"), "");
  const env = (...o) => b.ok("exec", "one", ...o, "--", "/work/probe", "env", "HOME");
  assert.equal(env(), "/tmp\n/work\n");
  assert.equal(env("--env", "HOME=/x=y", "--folder", "/tmp"), "/x=y\n/tmp\n");
  assert.match(b.vm("exec", "one", "--env", "x", "--", "y").err, /NAME=VALUE/);
  assert.equal(b.probe("one", "number"), "1\n");
  assert.equal(b.ok("exec", "one", "--root", "--", "/work/probe", "number"), "0\n");
});

test("a command can have our terminal", (t) => {
  const b = box(t);
  b.ok("start", "one", "--dir", b.folder("w"));
  assert.match(
    b.vm("exec", "one", "--terminal", "--", "/work/probe", "tty").err,
    /needs a terminal/,
  );
  const r = spawnSync(
    "/usr/bin/python3",
    [
      "-c",
      `import pty,os,sys,time,fcntl,termios,struct
pid,fd=pty.fork()
if pid==0:
    time.sleep(0.3); os.execv(sys.argv[1],[sys.argv[1],"exec","one","--terminal","--","/work/probe","tty"])
fcntl.ioctl(fd,termios.TIOCSWINSZ,struct.pack("HHHH",30,77,0,0))
time.sleep(2); os.write(fd,b"hello\\r"); out=b""
while True:
    try: d=os.read(fd,4096)
    except OSError: break
    if not d: break
    out+=d
os.write(1,out); sys.exit(os.waitstatus_to_exitcode(os.waitpid(pid,0)[1]))`,
      BIN,
    ],
    { env: b.env, encoding: "utf8", timeout: 30_000 },
  );
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.match(r.stdout, /size 30x77\r\nhello/);
});

test("files and folders go in and out as they are, and cannot land elsewhere", (t) => {
  const b = box(t);
  const w = b.folder("w");
  b.ok("start", "one", "--dir", w);
  const from = join(b.top, "from");
  mkdirSync(join(from, "deep/er"), { recursive: true });
  const big = Buffer.alloc(3 << 20, "abcdefg");
  writeFileSync(join(from, "deep/er/big"), big);
  writeFileSync(join(from, "empty"), "");
  writeFileSync(join(from, "deep/run me é"), "x", { mode: 0o755 });
  symlinkSync("../empty", join(from, "deep/link"));
  b.ok("cp", from, "one:/tmp/there");
  const back = join(b.top, "back");
  b.ok("cp", "one:/tmp/there", back);
  assert.ok(big.equals(readFileSync(join(back, "deep/er/big"))));
  assert.equal(readFileSync(join(back, "empty"), "utf8"), "");
  assert.equal(statSync(join(back, "deep/run me é")).mode & 0o777, 0o755);
  assert.equal(readlinkSync(join(back, "deep/link")), "../empty");
  // Into a folder that is there; over a file that is there.
  b.ok("cp", "one:/tmp/there/empty", back);
  mkdirSync(join(b.top, "into"));
  b.ok("cp", "one:/tmp/there", join(b.top, "into"));
  assert.ok(existsSync(join(b.top, "into/there/empty")));
  // A link in the way is replaced or refused, never followed.
  writeFileSync(join(b.top, "mine"), "mine");
  rmSync(join(back, "empty"));
  symlinkSync(join(b.top, "mine"), join(back, "empty"));
  b.ok("cp", "one:/tmp/there/empty", back);
  assert.equal(readFileSync(join(b.top, "mine"), "utf8"), "mine");
  rmSync(join(b.top, "into/there/deep"), { recursive: true });
  symlinkSync(b.top, join(b.top, "into/there/deep"));
  assert.match(b.vm("cp", "one:/tmp/there", join(b.top, "into")).err, /is in the way/);
  assert.equal(existsSync(join(b.top, "er")), false);
  assert.equal(b.vm("cp", "one:/tmp/none", back).code, 1);
  assert.match(b.vm("cp", join(b.top, "none"), "one:/tmp/x").err, /there is no/);
  assert.notEqual(b.vm("cp", join(from, "empty"), "one:/work/new").code, 0);
  assert.match(b.vm("cp", from, back).err, /one side is NAME/);
});

test("a port of the machine answers on this Mac, without a network", async (t) => {
  const b = box(t);
  b.ok("start", "one", "--dir", b.folder("w"));
  b.ok("exec", "one", "--detach", "--", "/work/probe", "echo");
  const door = spawn(BIN, ["forward", "one", "3000", "--as", "0"], { env: b.env });
  t.after(() => door.kill());
  const said = await new Promise((done) => door.stderr.once("data", (d) => done(d.toString())));
  const port = Number(/localhost:(\d+)/.exec(said)[1]);
  const ask = (text) =>
    new Promise((done, bad) => {
      const s = connect(port, "127.0.0.1");
      let got = "";
      s.on("data", (d) => (got += d));
      s.on("end", () => done(got));
      s.on("error", bad);
      s.end(text);
    });
  // `--detach` returns before the program listens: ask until it answers.
  const limit = Date.now() + 10_000;
  while (
    (await ask("up").then(
      (got) => got,
      () => "",
    )) !== "UP"
  ) {
    assert.ok(Date.now() < limit, "the port does not answer");
    await pause(50);
  }
  const many = Array.from({ length: 20 }, (_, i) => `hello ${i} `.repeat(i === 7 ? 200_000 : 3));
  assert.deepEqual(
    await Promise.all(many.map(ask)),
    many.map((m) => m.toUpperCase()),
  );
  assert.equal(b.probe("one", "words", "still"), "still\n");
});

test("a machine has a network only with --net, and each copy one of its own", (t) => {
  const b = box(t);
  const w = b.folder("w");
  b.ok("start", "off", "--dir", w);
  b.ok("start", "on", "--dir", w, "--net");
  assert.notEqual(b.vm("exec", "off", "--", "/work/probe", "reach").code, 0);
  assert.equal(b.vm("exec", "on", "--", "/work/probe", "reach").code, 0, "is this Mac online?");
  assert.match(b.probe("on", "read", "/etc/resolv.conf"), /^nameserver \d/);
  b.ok("snapshot", "on", "ready");
  b.ok("start", "copy", "--from", "ready");
  b.ok("pause", "on");
  b.ok("resume", "on");
  const router = (m) => b.probe(m, "read", "/etc/resolv.conf");
  assert.notEqual(router("on"), router("copy"));
  // Ranges that macOS chooses are never given back; ours are.
  for (const m of ["on", "copy"]) assert.match(router(m), /^nameserver 10\.213\./);
  for (const m of ["on", "copy"])
    assert.equal(b.vm("exec", m, "--", "/work/probe", "reach").code, 0, m);
});

test("the process that runs a machine is held by the Mac's sandbox", (t) => {
  const b = box(t);
  b.ok("start", "jailed", "--dir", b.folder("w"), "--rw");
  const [pid] = execFileSync("/usr/bin/pgrep", ["-f", "hold jailed$"]).toString().split("\n");
  const held = "import ctypes,sys;print(ctypes.CDLL(None).sandbox_check(int(sys.argv[1]),None,0))";
  assert.equal(execFileSync("/usr/bin/python3", ["-c", held, pid]).toString().trim(), "1");
  // What it may not do, and what keeping this machine takes: 1 is refused.
  const asks = `import ctypes, sys
lib = ctypes.CDLL(None)
lib.sandbox_check.argtypes = [ctypes.c_int, ctypes.c_char_p, ctypes.c_int]
for ask in sys.argv[2:]:
    op, path = ask.split("=", 1)
    print(lib.sandbox_check(int(sys.argv[1]), op.encode(), 1, ctypes.c_char_p(path.encode())))`;
  // A file that is not there is always answered with 1, whoever is asked about,
  // so only what exists is asked for, and a process without a sandbox must say 0.
  const answers = (who, op, paths) =>
    execFileSync("/usr/bin/python3", ["-c", asks, who, ...paths.map((path) => `${op}=${path}`)])
      .toString()
      .trim()
      .split("\n");
  const refused = (op, paths) => {
    const there = paths.filter((path) => existsSync(path));
    assert.ok(there.length > 0, `none of ${paths}`);
    assert.deepEqual(
      answers(pid, op, there),
      there.map(() => "1"),
      `${op} ${there}`,
    );
    assert.deepEqual(
      answers(`${process.pid}`, op, there),
      there.map(() => "0"),
      `${op} ${there}`,
    );
  };
  const mine = realpathSync(homedir());
  refused("file-write-create", [mine, join(mine, "Documents"), join(mine, ".zshrc")]);
  const secrets = [".ssh", ".aws/credentials", ".gnupg", ".docker/config.json", ".netrc"]
    .concat([".config/gh/hosts.yml", "Library/Keychains", ".git-credentials"])
    .map((name) => join(mine, name));
  refused("file-read-data", secrets);
  const kept = realpathSync(b.env.MICROVM_HOME);
  assert.deepEqual(answers(pid, "file-write-create", [kept, "/private/tmp"]), ["0", "0"]);
  assert.deepEqual(answers(pid, "file-read-data", ["/usr/bin/true"]), ["0"]);
  // It still does all that keeping a machine takes.
  b.probe("jailed", "write", "/work/new");
  b.ok("snapshot", "jailed", "kept");
  b.ok("pause", "jailed");
  assert.equal(b.probe("jailed", "read", "/work/note"), "w\n");
});

test("more folders, each at its place and with its own leave to write", (t) => {
  const b = box(t);
  const [w, x, y] = ["w", "x", "y"].map(b.folder);
  b.ok("start", "one", "--dir", w, "--share", `${x}:/data/x`, "--share", `${y}:/y:rw`);
  assert.equal(b.probe("one", "read", "/data/x/note"), "x\n");
  assert.equal(b.vm("exec", "one", "--", "/work/probe", "write", "/data/x/new").code, 1);
  b.probe("one", "write", "/y/new");
  assert.ok(existsSync(join(y, "new")));
  b.ok("pause", "one");
  assert.equal(b.probe("one", "read", "/data/x/note"), "x\n");
  assert.equal(b.probe("one", "read", "/y/note"), "y\n");
  assert.match(b.vm("start", "two", "--dir", w, "--share", x).err, /write --share as/);
  assert.match(b.vm("start", "two", "--share", `${homedir()}:/h`).err, /holds your home/);
});

test("an idle machine pauses by itself, but not while something runs", async (t) => {
  const b = box(t);
  b.ok("start", "one", "--dir", b.folder("w"), "--idle", "2");
  b.ok("exec", "one", "--detach", "--", "/work/probe", "sleep");
  await pause(4000);
  assert.equal(b.list()[0].state, "running");
  b.ok("kill", "one", "1", "--signal", "9");
  await pause(6000);
  assert.equal(b.list()[0].state, "paused");
  assert.equal(b.probe("one", "words", "awake"), "awake\n");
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

test(
  "a disk of its own keeps what is written, also through a pause, and copies go their own way",
  { skip: !mke2fs && "needs mke2fs (brew install e2fsprogs)" },
  (t) => {
    const b = box(t);
    const root = join(b.top, "root"),
      disk = join(b.top, "disk.ext4");
    mkdirSync(join(root, "opt"), { recursive: true });
    execFileSync(mke2fs, ["-q", "-t", "ext4", "-d", root, "-E", "root_owner=0:0", disk, "16M"], {
      stdio: "pipe",
    });
    const before = readFileSync(disk);
    const write = (m, p) => b.ok("exec", m, "--root", "--", "/work/probe", "write", p);
    b.ok("start", "one", "--dir", b.folder("w"), "--disk", disk, "--own-disk");
    write("one", "/opt/first");
    b.ok("snapshot", "one", "ready");
    write("one", "/opt/second");
    b.ok("pause", "one");
    assert.equal(b.probe("one", "read", "/opt/second"), "from the guest\n");
    b.ok("start", "two", "--from", "ready");
    assert.equal(b.probe("two", "read", "/opt/first"), "from the guest\n");
    assert.equal(b.vm("exec", "two", "--", "/work/probe", "read", "/opt/second").code, 1);
    assert.ok(before.equals(readFileSync(disk)));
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
  const keeper = Number(readFileSync(join(b.env.MICROVM_HOME, "machines/one/pid"), "utf8"));
  process.kill(keeper, "SIGKILL");
  // The signal is only sent when this returns; the keeper is given 3 s to be gone.
  const until = Date.now() + 3000;
  let seen = b.list();
  while (seen[0].state !== "lost" && Date.now() < until) seen = b.list();
  const left = spawnSync("ps", ["-o", "pid,stat,command", "-p", String(keeper)]).stdout.toString();
  assert.equal(seen[0].state, "lost", `${JSON.stringify(seen)}, the keeper ${keeper}: ${left}`);
  no(/ended without being paused/, "exec", "one", "--", "y");
  b.ok("stop", "one");
  assert.equal(readFileSync(join(w, "note"), "utf8"), "w\n");
});
