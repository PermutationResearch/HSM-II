// The settings of the server: what `serve start` is given, the environment and
// the settings file.

import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { existsSync, readFileSync, writeFileSync, mkdirSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";

import { lab } from "./lab.mjs";

const linux = process.platform === "linux";
const options = (at) =>
  readFileSync("/proc/self/mounts", "utf8")
    .split("\n")
    .find((line) => line.split(" ")[1] === at)
    ?.split(" ")[3]
    .split(",");

const mounted = (t, env = {}) => {
  const l = lab(t, { a: "one\n" });
  Object.assign(l.env, env);
  l.at = join(l.root, "m");
  l.ok("new", ".", "--name", "c", "--copy");
  return l;
};

test("serve takes the settings of ovnfs's daemon, and refuses values that are none", (t) => {
  const l = mounted(t);
  for (const bad of [
    ["--nfs-io-size", "3000"],
    ["--nfs-io-size", "2M"],
    ["--blob-cache", "lots"],
  ]) {
    const r = l.run("serve", "start", ...bad);
    assert.equal(r.status, 2, bad.join(" "));
  }
  assert.match(l.run("serve", "status", "--fsync").stderr, /go with serve start or restart/);
  l.ok("serve", "start", "--blob-cache", "8M", "--nfs-xattrs", "--nfs-nointr");
  const status = JSON.parse(l.ok("--json", "serve", "status"));
  const command = execFileSync("ps", ["-o", "command=", "-p", `${status.pid}`], {
    encoding: "utf8",
  });
  assert.match(command, /--memory 8388608/);
});

test("ovnfs cache sizes keep write-through independent of the read cache", (t) => {
  const l = mounted(t, { OVNFS_MEMORY: "2M", OVNFS_BLOB_CACHE: "4M" });
  const check = (read, write) => {
    const { pid } = JSON.parse(l.ok("--json", "serve", "status"));
    const args = execFileSync("ps", ["-o", "command=", "-p", String(pid)], { encoding: "utf8" });
    assert.match(args, new RegExp(`--memory ${read} --write-memory ${write}(?:\\s|$)`));
  };
  l.ok("serve", "start", "--ovnfs");
  check(4194304, 2097152);
  l.ok("serve", "restart", "--ovnfs", "--memory", "0", "--blob-cache", "1");
  check(1, 0);
  l.ok("serve", "restart", "--memory", "1M");
  check(1048576, 0);
  delete l.env.OVNFS_MEMORY;
  delete l.env.OVNFS_BLOB_CACHE;
  l.ok("serve", "restart", "--ovnfs");
  check(536870912, 1073741824);
  l.env.CHECKOUTS_BLOB_CACHE = "1";
  l.ok("serve", "restart");
  check(1, 0);
  assert.match(
    l.run("serve", "restart", "--ovnfs", "--write-memory", "8M").stderr,
    /--write-memory/,
  );
  l.env.OVNFS_MEMORY = "lots";
  assert.match(l.run("serve", "restart", "--ovnfs").stderr, /not a size/);
  check(1, 0);
});

// `ticket` prints the line a Mac would mount by, with the settings in it.
test("a Mac's mounts take --nfs-nointr, --nfs-io-size and --atime", (t) => {
  const l = mounted(t);
  const listen = ["--listen", "127.0.0.1:0", "--allow", "127.0.0.1"];
  l.ok("serve", "start", ...listen);
  const line = () => l.ok("ticket", "c").match(/macOS: .*/)[0];
  assert.match(line(), /soft,intr.*rsize=524288,wsize=524288,noatime /);
  l.ok("serve", "restart", ...listen, "--nfs-nointr", "--nfs-io-size", "64K", "--atime");
  assert.match(line(), /hard,nointr.*rsize=65536,wsize=65536 /);
});

test("a FUSE mount leaves access times alone unless --atime", { skip: !linux }, (t) => {
  const l = mounted(t);
  l.ok("serve", "start");
  l.ok("mount", "--proto", "fuse", "c", l.at);
  assert.ok(options(l.at).includes("noatime"), options(l.at));
  l.ok("unmount", l.at);
  l.ok("serve", "restart", "--atime");
  l.ok("mount", "--proto", "fuse", "c", l.at);
  assert.ok(!options(l.at).includes("noatime"), options(l.at));
});

test("the environment and the settings file set them too", { skip: !linux }, (t) => {
  const l = mounted(t, { CHECKOUTS_PROTO: "fuse" });
  const config = join(l.root, "config");
  mkdirSync(join(config, "checkouts"), { recursive: true });
  writeFileSync(join(config, "checkouts/settings"), "atime: true\n");
  l.env.XDG_CONFIG_HOME = config;
  l.ok("mount", "c", l.at);
  assert.match(readFileSync("/proc/self/mounts", "utf8"), new RegExp(` ${l.at} fuse`));
  assert.ok(!options(l.at).includes("noatime"), options(l.at));
});

// Watched from outside: the calls the server makes to have files reach a disk.
const traced = spawnSync("sudo", ["-n", "strace", "-V"]).status === 0;
for (const proto of ["nfs", "fuse"]) {
  test(`with --fsync, a sync through ${proto} reaches the disk`, { skip: !traced }, async (t) => {
    const l = mounted(t);
    const count = async (...flags) => {
      l.ok("serve", "restart", ...flags);
      l.ok("mount", "--proto", proto, "c", l.at);
      const { pid } = JSON.parse(l.ok("--json", "serve", "status"));
      const out = join(l.root, "trace");
      const tracer = spawn(
        "sudo",
        ["-n", "strace", "-f", "-e", "trace=fsync,fdatasync", "-o", out, "-p", `${pid}`],
        { stdio: ["ignore", "ignore", "pipe"] },
      );
      await new Promise((done) => tracer.stderr.once("data", done));
      execFileSync("dd", [`of=${join(l.at, "a")}`, "conv=fsync", "status=none"], {
        input: "two\n",
      });
      l.ok("unmount", l.at);
      // It ends with the server it watches.
      l.ok("serve", "stop");
      await new Promise((done) => tracer.on("close", done));
      return (readFileSync(out, "utf8").match(/f(data)?sync\(/g) ?? []).length;
    };
    assert.equal(await count(), 0);
    assert.ok((await count("--fsync")) > 0);
  });
}

const shared =
  existsSync("/etc/fuse.conf") && /^user_allow_other/m.test(readFileSync("/etc/fuse.conf", "utf8"));
test("--allow-other lets other users use a FUSE mount", { skip: !shared }, (t) => {
  const l = mounted(t);
  l.ok("serve", "start", "--allow-other");
  l.ok("mount", "--proto", "fuse", "c", l.at);
  assert.ok(options(l.at).includes("allow_other"), options(l.at));
});
