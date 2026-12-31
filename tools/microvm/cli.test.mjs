// Starts real machines. Build first, and name the guest kernel:
//   ./build.sh && MICROVM_KERNEL=... node --test cli.test.mjs
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join, resolve } from "node:path";
import test, { after } from "node:test";

const here = import.meta.dirname;
const BIN = process.env.MICROVM_BIN ?? resolve(here, "microvm");
const kit = mkdtempSync(join(tmpdir(), "microvm-kit-"));
after(() => rmSync(kit, { recursive: true, force: true }));
execFileSync(join(here, "build-native.sh"), [join(here, "native/probe.c"), join(kit, "probe")]);

function box(t) {
  const top = mkdtempSync(join(tmpdir(), "microvm-test-"));
  t.after(() => rmSync(top, { recursive: true, force: true }));
  const dir = join(top, "work"),
    temp = join(top, "temp");
  mkdirSync(dir);
  mkdirSync(temp);
  writeFileSync(join(dir, "probe"), readFileSync(join(kit, "probe")), { mode: 0o755 });
  writeFileSync(join(top, "secret"), "secret");
  const run = (options, ...words) => {
    const r = spawnSync(
      BIN,
      [
        "run",
        "--dir",
        dir,
        ...(options.includes("--seconds") ? [] : ["--seconds", "30"]),
        ...options,
        "--",
        "/work/probe",
        ...words,
      ],
      { env: { ...process.env, TMPDIR: temp }, maxBuffer: 1e8 },
    );
    return {
      code: r.status,
      out: r.stdout.toString(),
      err: r.stderr.toString(),
      size: r.stdout.length,
    };
  };
  return { top, dir, temp, run };
}

test(
  "FTLC builds on the host and runs isolated C++ with literal arguments",
  {
    skip: !existsSync(join(homedir(), "hsm-stack/ftlc")) && "run tools/ftlc.sh setup",
  },
  (t) => {
    const { dir, temp } = box(t);
    const source = join(dir, "two words.cpp"),
      app = join(dir, "app");
    const env = { ...process.env, MICROVM_BIN: BIN, TMPDIR: temp };
    const invoke = (...args) =>
      spawnSync(join(here, "../ftlc.sh"), args, { encoding: "utf8", env });
    writeFileSync(
      source,
      `
#include <algorithm>
#include <cstdio>
#include <vector>
int main(int argc, char **argv) {
  std::vector<int> v{4, 1, 2};
  std::ranges::sort(v);
#ifdef __linux__
  if (std::fopen("/work/probe", "r") || std::fopen("/work/new", "w")) return 42;
#endif
  if (argc != 2) return 43;
  std::printf("%d %s\\n", v.front(), argv[1]);
  return 7;
}`,
    );
    const build = invoke("build", source, "-o", app);
    assert.equal(build.status, 0, build.stderr);
    const arg = "two words $HOME";
    for (const outcome of [
      spawnSync(app, [arg], { encoding: "utf8" }),
      invoke("run", source, arg),
    ]) {
      assert.equal(outcome.status, 7, outcome.stderr);
      assert.equal(outcome.stdout, "1 two words $HOME\n");
    }
    writeFileSync(source, "int main( {");
    const bad = invoke("run", source);
    assert.equal(bad.status, 1, bad.stderr);
    assert.match(bad.stderr + bad.stdout, /error/i);
    assert.deepEqual(readdirSync(temp), []);
  },
);

test("a command's words, output and exit code come through", (t) => {
  const b = box(t);
  assert.deepEqual(b.run([], "words", "two words", "$HOME", "é", ""), {
    code: 0,
    out: "two words\n$HOME\né\n\n",
    err: "",
    size: 20,
  });
  assert.equal(b.run([], "seven").code, 7);
  assert.deepEqual(readdirSync(b.temp), []);
});

test("it is an ordinary user in there, who cannot mount, stop the machine or touch its first program", (t) => {
  const b = box(t);
  assert.equal(b.run([], "user").code, 0);
  assert.equal(b.run([], "root").code, 0);
});

test("the folder is read-only unless asked", (t) => {
  const b = box(t);
  assert.equal(b.run([], "write", "/work/new").code, 1);
  assert.equal(existsSync(join(b.dir, "new")), false);
  assert.equal(b.run(["--rw"], "write", "/work/new").code, 0);
  assert.equal(readFileSync(join(b.dir, "new"), "utf8"), "from the guest\n");
});

test("nothing else of the Mac is there, not even through a link or ..", (t) => {
  const b = box(t);
  symlinkSync(join(b.top, "secret"), join(b.dir, "link"));
  symlinkSync("../secret", join(b.dir, "near"));
  for (const path of ["/work/link", "/work/near", "/work/../secret", join(b.top, "secret")])
    assert.equal(b.run([], "read", path).code, 1, path);
  assert.equal(b.run([], "list", homedir()).code, 1);
});

test("no network hardware is attached", (t) => {
  // The kernel also makes placeholders for tunnels; "virtual" means no hardware is behind them.
  const b = box(t);
  const names = (path) => b.run([], "list", path).out.trim().split("\n").sort();
  assert.ok(names("/sys/class/net").includes("lo"));
  assert.deepEqual(names("/sys/class/net"), names("/sys/devices/virtual/net"));
});

test("time and output are limited", (t) => {
  const b = box(t);
  const slow = b.run(["--seconds", "3"], "sleep");
  assert.equal(slow.code, 124);
  assert.match(slow.err, /stopped after 3 seconds/);
  const loud = b.run([], "flood");
  assert.equal(loud.code, 125);
  assert.equal(loud.size, 8 << 20);
});

test("a command cannot make up how it ended", (t) => {
  const b = box(t);
  assert.equal(b.run([], "forge").code, 9);
  assert.equal(b.run([], "linger").code, 9);
  assert.equal(b.run(["--seconds", "3"], "forge", "wait").code, 124);
});

const mke2fs = [
  "/opt/homebrew/opt/e2fsprogs/sbin/mke2fs",
  "/usr/local/opt/e2fsprogs/sbin/mke2fs",
].find(existsSync);
test(
  "a disk image is the system it runs in, and stays as it was",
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
    const before = readFileSync(disk);
    const got = b.run(["--disk", disk], "read", "/opt/note");
    assert.deepEqual([got.code, got.out], [0, "on the disk\n"], got.err);
    assert.equal(b.run(["--disk", disk], "write", "/tmp/x").code, 0);
    assert.ok(before.equals(readFileSync(disk)));
  },
);

test("a missing program, a bad kernel and a folder that is too wide are refused", (t) => {
  const b = box(t);
  const run = (args, env = {}) => {
    const r = spawnSync(BIN, ["run", ...args], {
      encoding: "utf8",
      env: { ...process.env, ...env },
    });
    return [r.status, r.stderr + r.stdout];
  };
  const missing = run(["--dir", b.dir, "--", "/work/none"]);
  assert.equal(missing[0], 127);
  assert.match(missing[1], /cannot run \/work\/none/);
  for (const dir of [homedir(), "/", "/Users"])
    assert.match(run(["--dir", dir, "--", "x"])[1], /holds your home folder/);
  assert.match(
    run(["--dir", b.dir, "--", "x"], { MICROVM_KERNEL: "/nowhere" })[1],
    /no guest kernel/,
  );
  assert.equal(
    run(["--dir", b.dir, "--seconds", "5", "--", "x"], {
      MICROVM_KERNEL: join(b.dir, "probe"),
    })[0] === 0,
    false,
  );
});
