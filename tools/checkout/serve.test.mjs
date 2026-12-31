// The server and its mounts, with macOS's own NFS client. Build first:
//   blood build -o checkout && node --test serve.test.mjs
import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import {
  writeSync,
  openSync,
  fsyncSync,
  closeSync,
  chmodSync,
  existsSync,
  lstatSync,
  mkdirSync,
  readFileSync,
  readSync,
  readdirSync,
  readlinkSync,
  renameSync,
  rmSync,
  rmdirSync,
  statSync,
  symlinkSync,
  truncateSync,
  utimesSync,
  writeFileSync,
} from "node:fs";
import { connect, createServer } from "node:net";
import { join } from "node:path";
import test from "node:test";
import { BIN, lab, mountTable, hasSmb, smb, runningFor, slam } from "./lab.mjs";

// A Linux as it comes has no `mount_nfs`, and mounts by FUSE.
const hasNfs = existsSync("/sbin/mount_nfs");
const needsNfs = { skip: !hasNfs };

const FILES = { a: "hello\n", "d/b": "two\n" };

/** A lab with a folder of its own to mount in. */
export function mounts(t, files = FILES, git = true) {
  const l = lab(t, files, git);
  l.at = join(l.root, "m");
  l.read = (p) => readFileSync(join(l.at, p), "utf8");
  return l;
}

test("a client that leaves at once ends no door of the server", async (t) => {
  const l = mounts(t);
  l.ok("new", ".", "--name", "c", "--copy");
  l.ok("serve", "start", "--listen", "127.0.0.1:0", "--allow", "127.0.0.1");
  const before = JSON.parse(l.ok("--json", "serve", "status"));
  const near = { port: before.port, host: "127.0.0.1" };
  const far = { port: Number(before.listen.split(":")[1]), host: "127.0.0.1" };
  const sock = { path: join(l.env.CHECKOUTS_STATE, "serve", "sock") };
  for (const door of [near, far, sock]) await slam(door);
  assert.equal(JSON.parse(l.ok("--json", "serve", "status")).pid, before.pid);
  for (const door of [near, far])
    await new Promise((done, failed) => {
      const socket = connect(door, () => {
        // NULL of NFS version 3.
        const call = [0x80000028, 7, 0, 2, 100003, 3, 0, 0, 0, 0, 0];
        socket.write(Buffer.from(call.flatMap((n) => [n >>> 24, n >>> 16, n >>> 8, n])));
      });
      socket.once("data", () => (socket.destroy(), done()));
      socket.once("error", failed);
    });
});

test("serve starts on this machine only, reports, logs and stops", (t) => {
  const l = mounts(t);
  assert.equal(l.run("serve", "status").status, 1);
  const port = Number(l.ok("serve", "start").match(/127\.0\.0\.1:(\d+)/)[1]);
  const status = JSON.parse(l.ok("--json", "serve", "status"));
  assert.equal(status.port, port);
  const listening = execFileSync(
    "lsof",
    ["-a", "-nP", "-p", String(status.pid), "-iTCP", "-sTCP:LISTEN"],
    {
      encoding: "utf8",
    },
  );
  assert.match(listening, new RegExp(`127\\.0\\.0\\.1:${port} `));
  assert.doesNotMatch(listening, new RegExp(`\\*:${port}`));
  assert.match(l.ok("serve", "logs"), /serving on 127/);
  assert.equal(JSON.parse(l.ok("--json", "serve", "start")).pid, status.pid, "one server only");
  l.ok("serve", "stop");
  assert.equal(l.run("serve", "status").status, 1);
  assert.throws(() => process.kill(status.pid, 0));
});

test("a mounted checkout takes reads, writes, renames, links and attributes", (t) => {
  const l = mounts(t);
  l.ok("new", ".", "--name", "c", "--copy");
  l.ok("mount", "c", l.at);
  const source = hasNfs ? "127\\.0\\.0\\.1:/c/\\S+ on" : "on";
  assert.match(mountTable(), new RegExp(`${source} ${l.at} \\(${hasNfs ? "nfs" : "fuse"}`));
  const at = (p) => join(l.at, p);
  const under = (p) => readFileSync(join(l.work, p), "utf8");
  assert.deepEqual(readdirSync(l.at).sort(), [".git", "a", "d"]);
  assert.equal(l.read("d/b"), "two\n");

  writeFileSync(at("a"), "more\n", { flag: "a" });
  assert.equal(under("a"), "hello\nmore\n");
  mkdirSync(at("x/y"), { recursive: true });
  writeFileSync(at("x/y/z"), "deep\n");
  renameSync(at("x"), at("x2"));
  renameSync(at("x2/y/z"), at("x2/z"));
  assert.equal(under("x2/z"), "deep\n");
  assert.ok(!existsSync(join(l.work, "x")));
  symlinkSync("a", at("link"));
  assert.equal(readlinkSync(at("link")), "a");
  assert.equal(readlinkSync(join(l.work, "link")), "a");

  chmodSync(at("x2/z"), 0o755);
  assert.equal(statSync(join(l.work, "x2/z")).mode & 0o777, 0o755);
  utimesSync(at("a"), 1577854800, 1577854800);
  assert.equal(statSync(join(l.work, "a")).mtimeMs, 1577854800000);
  truncateSync(at("a"), 2);
  assert.equal(under("a"), "he");

  // More than one read and one write can carry.
  const big = Buffer.alloc(3 * 1024 * 1024);
  for (let i = 0; i < big.length; i += 4) big.writeUInt32BE(i, i);
  writeFileSync(at("big"), big);
  assert.ok(readFileSync(join(l.work, "big")).equals(big));
  writeFileSync(join(l.work, "big2"), big);
  assert.ok(readFileSync(at("big2")).equals(big));

  rmSync(at("x2/z"));
  rmdirSync(at("x2/y"));
  rmdirSync(at("x2"));
  rmSync(at("link"));
  assert.ok(!existsSync(join(l.work, "x2")));
  assert.throws(() => lstatSync(at("x2")), /ENOENT/);

  // More names than fit in one answer.
  mkdirSync(join(l.work, "many"));
  const names = Array.from({ length: 2000 }, (_, i) => `file-${String(i).padStart(60, "0")}`);
  for (const n of names) writeFileSync(join(l.work, "many", n), "");
  assert.deepEqual(readdirSync(at("many")).sort(), names);

  const git = execFileSync("git", ["status", "--porcelain", "--", "a", "d"], {
    cwd: l.at,
    encoding: "utf8",
  });
  assert.equal(git, " M a\n");
  assert.match(l.ok("diff", "c"), /a/);

  l.ok("unmount", l.at);
  assert.ok(!mountTable().includes(l.at));
  assert.deepEqual(readdirSync(l.at), []);
});

test("a snapshot mounts read-only", (t) => {
  const l = mounts(t);
  l.ok("new", ".", "--name", "c");
  l.edit("a", "as it was\n");
  const id = l.ok("snap", "c").match(/\d+/)[0];
  l.edit("a", "later\n");
  l.ok("mount", `snap:${id}`, l.at);
  assert.equal(l.read("a"), "as it was\n");
  assert.equal(l.read("d/b"), "two\n");
  assert.deepEqual(readdirSync(l.at).sort(), ["a", "d"]);
  assert.throws(() => writeFileSync(join(l.at, "a"), "x"), /EROFS/);
  assert.throws(() => writeFileSync(join(l.at, "new"), "x"), /EROFS/);
});

test("the server mounts nothing without the ticket of the mount command", (t) => {
  const l = mounts(t);
  l.ok("new", ".", "--name", "c", "--lazy");
  const { port } = JSON.parse(l.ok("--json", "serve", "start"));
  mkdirSync(l.at);
  const options = `vers=3,tcp,port=${port},mountport=${port},noresvport,locallocks,soft,retrycnt=0`;
  for (const path of ["/c", "/c/0000000000000000"]) {
    const r = spawnSync("/sbin/mount_nfs", ["-o", options, `127.0.0.1:${path}`, l.at], {
      encoding: "utf8",
    });
    assert.notEqual(r.status, 0, path);
  }
  assert.ok(!mountTable().includes(l.at));
});

test("a lazy checkout shows the source as it was, without copying it", (t) => {
  const l = mounts(t, { ...FILES, ".gitignore": "node_modules/\nbig/\n", gone: "x\n" });
  l.put("a", "hello\nnot committed\n");
  l.put("new", "n\n");
  l.put("node_modules/m/i.js", "m");
  l.put("big/data", "1");
  l.put(".env", "KEY=1");
  l.ok("new", ".", "--name", "c", "--lazy");
  assert.match(mountTable(), new RegExp(` on ${l.work} \\(${hasNfs ? "nfs" : "fuse"}`));
  // The private folder holds no file of the source that nothing has changed.
  const upper = join(l.root, "state", "c", "upper");
  assert.ok(!existsSync(join(upper, "a")) && !existsSync(join(upper, "d/b")));
  // Later changes of the source do not show.
  l.put("d/b", "changed later\n");
  const at = (p) => join(l.work, p);
  assert.equal(readFileSync(at("a"), "utf8"), "hello\nnot committed\n");
  assert.equal(readFileSync(at("d/b"), "utf8"), "two\n");
  assert.equal(readFileSync(at("new"), "utf8"), "n\n");
  assert.equal(readFileSync(at("node_modules/m/i.js"), "utf8"), "m");
  assert.deepEqual(
    [".env", "big"].map((p) => existsSync(at(p))),
    [false, true],
  );
  assert.equal(l.ok("diff", "c"), "");
  assert.equal(
    execFileSync("git", ["status", "--porcelain", "--", "d", "gone"], {
      cwd: l.work,
      encoding: "utf8",
    }),
    "",
  );
});

test("diff, snapshot, apply, fork and rm work on a lazy checkout", (t) => {
  const l = mounts(t, { ...FILES, gone: "x\n", "old/f": "f\n" });
  l.ok("new", ".", "--name", "c", "--lazy");
  const at = (p) => join(l.work, p);
  writeFileSync(at("a"), "one\n");
  rmSync(at("gone"));
  renameSync(at("old"), at("moved"));
  writeFileSync(at("added"), "add\n");
  assert.equal(l.ok("diff", "c"), "M\ta\nA\tadded\nD\tgone\nA\tmoved/f\nD\told/f");
  const id = l.ok("snap", "c").match(/\d+/)[0];

  // Unmounted by hand or by stopping the server: the next command mounts it.
  l.ok("serve", "stop");
  assert.ok(!mountTable().includes(l.work));
  assert.equal(l.ok("diff", "c").split("\n").length, 5);
  assert.equal(readFileSync(at("a"), "utf8"), "one\n");
  assert.ok(!existsSync(at("gone")) && !existsSync(at("old")));

  l.ok("fork", "c", "--name", "f", "--at", id);
  const fork = join(l.root, "work", "f");
  assert.equal(readFileSync(join(fork, "added"), "utf8"), "add\n");
  writeFileSync(join(fork, "added"), "fork\n");
  assert.equal(readFileSync(at("added"), "utf8"), "add\n");
  l.ok("rm", "f", "--force");
  assert.ok(!existsSync(fork));

  l.ok("apply", "c");
  assert.equal(l.has("a"), "one\n");
  assert.equal(l.has("added"), "add\n");
  assert.equal(l.has("moved/f"), "f\n");
  assert.ok(!existsSync(join(l.src, "gone")) && !existsSync(join(l.src, "old/f")));

  l.ok("rm", "c", "--force");
  assert.ok(!existsSync(l.work));
  assert.ok(!mountTable().includes(l.root));
  // Its snapshot outlives it.
  l.ok("new", "--from", id, "--name", "g", "--lazy");
  assert.equal(readFileSync(join(l.root, "work", "g", "added"), "utf8"), "add\n");
});

/** A second "machine": a real `sshd` of our own on 127.0.0.1, whose sessions
 * keep their records and checkouts in a folder of their own. */
async function linked(t) {
  const l = mounts(t);
  const dir = join(l.root, "sshd");
  const far = join(l.root, "hosts", "box");
  for (const d of [dir, far, join(l.root, "bin")]) mkdirSync(d, { recursive: true });
  symlinkSync(BIN, join(l.root, "bin/checkout"));
  for (const key of ["host", "me"]) {
    execFileSync("ssh-keygen", ["-q", "-t", "ed25519", "-N", "", "-f", join(dir, key)]);
  }
  writeFileSync(join(dir, "keys"), readFileSync(join(dir, "me.pub")), { mode: 0o600 });
  const port = await new Promise((done) => {
    const s = createServer().listen(0, "127.0.0.1", () => {
      const { port } = s.address();
      s.close(() => done(port));
    });
  });
  const path = `${join(l.root, "bin")}:${process.env.PATH}`;
  writeFileSync(
    join(dir, "sshd_config"),
    `Port ${port}
ListenAddress 127.0.0.1
HostKey ${dir}/host
AuthorizedKeysFile ${dir}/keys
PidFile ${dir}/pid
StrictModes no
PasswordAuthentication no
SetEnv PATH=${path} CHECKOUTS_DIR=${far}/agent-checkouts CHECKOUTS_STATE=${far}/state
`,
  );
  const client = (name, at) => `Host ${name}
  HostName 127.0.0.1
  Port ${at}
  IdentityFile ${dir}/me
  IdentitiesOnly yes
  UserKnownHostsFile ${dir}/known
  StrictHostKeyChecking no
  LogLevel ERROR
`;
  writeFileSync(join(dir, "ssh_config"), client("box", port) + client("down", 1));
  writeFileSync(
    join(l.root, "bin/ssh"),
    `#!/bin/sh\nexec /usr/bin/ssh -F ${dir}/ssh_config "$@"\n`,
    {
      mode: 0o755,
    },
  );
  const sshd = spawn("/usr/sbin/sshd", [
    "-D",
    "-f",
    join(dir, "sshd_config"),
    "-E",
    join(dir, "log"),
  ]);
  l.cleanup.push(() => sshd.kill());
  l.env.PATH = `${join(l.root, "bin")}:${l.env.PATH}`;
  /** A path on the other machine. */
  l.far = (p) => join(far, p);
  /** Runs `checkout` there. */
  l.there = (...a) => {
    const r = spawnSync(join(l.root, "bin/ssh"), ["box", `checkout ${a.join(" ")}`], {
      encoding: "utf8",
      env: l.env,
    });
    assert.equal(r.status, 0, r.stderr);
    return r.stdout.trimEnd();
  };
  for (let i = 0; ; i++) {
    const r = spawnSync(join(l.root, "bin/ssh"), ["box", "true"], { encoding: "utf8", env: l.env });
    if (r.status === 0) break;
    assert.ok(i < 100, `no sshd: ${r.stderr}`);
    await new Promise((done) => setTimeout(done, 50));
  }
  return l;
}

test("a linked machine's checkouts are listed and opened without copying files", async (t) => {
  const l = await linked(t);
  l.there("new", l.src, "--name", "far");
  writeFileSync(l.far("agent-checkouts/far/a"), "over there\n");
  assert.equal(l.run("link", "down").status, 1);
  // A `checkout` that is not the one on the PATH there, and leaves a mark.
  const other = join(l.root, "bin/far one");
  writeFileSync(other, `#!/bin/sh\necho "$*" >>"${l.root}/asked"\nexec "${BIN}" "$@"\n`, {
    mode: 0o755,
  });
  assert.equal(l.run("link", "box", "--remote-bin", join(l.root, "missing")).status, 1);
  l.ok("link", "box", "--remote-bin", other);
  assert.match(readFileSync(join(l.root, "asked"), "utf8"), /--json ls/);
  assert.match(l.ok("link"), /box\n {2}box:far {2}changed/);
  l.ok("new", "box:far", "--name", "c");
  assert.match(readFileSync(join(l.root, "asked"), "utf8"), /tree far/);
  const at = (p) => join(l.work, p);
  // No file was fetched yet: the store has trees, and no blob of `d/b`.
  const store = join(l.root, "state", "c", "git");
  const blob = l.git("rev-parse", "HEAD:d/b");
  const have = () =>
    spawnSync("git", [`--git-dir=${store}`, "cat-file", "-e", blob], {
      env: { ...l.env, GIT_NO_LAZY_FETCH: "1" },
    }).status === 0;
  assert.ok(!have());
  assert.equal(readFileSync(at("d/b"), "utf8"), "two\n");
  assert.ok(have());
  assert.equal(readFileSync(at("a"), "utf8"), "over there\n");

  writeFileSync(at("new"), "from here\n");
  assert.equal(l.ok("diff", "c"), "A\tnew");
  assert.equal(l.run("apply", "c").status, 1);
  l.ok("push", "c");
  assert.equal(readFileSync(l.far("agent-checkouts/far/new"), "utf8"), "from here\n");
  writeFileSync(l.far("agent-checkouts/far/later"), "later\n");
  l.ok("pull", "c");
  assert.equal(readFileSync(at("later"), "utf8"), "later\n");

  l.ok("rm", "c", "--force");
  l.ok("unlink", "box");
  assert.equal(l.ok("link"), "");
});

test("attach --lazy mounts a checkout on the other machine until it is stopped", async (t) => {
  const l = await linked(t);
  l.ok("new", ".", "--name", "c", "--lazy");
  const child = spawn(BIN, ["attach", "c", "--to", `box:${l.far("seen")}`, "--lazy"], {
    cwd: l.src,
    env: l.env,
    stdio: ["pipe", "pipe", "pipe"],
  });
  l.cleanup.push(() => child.kill());
  const ended = new Promise((done) => child.on("exit", done));
  await new Promise((done, failed) => {
    child.stdout.on("data", (d) => String(d).includes("mounted") && done());
    let said = "";
    child.stderr.on("data", (d) => (said += d));
    child.on("exit", (code) => failed(new Error(`ended with ${code}: ${said}`)));
  });
  assert.equal(readFileSync(l.far("seen/d/b"), "utf8"), "two\n");
  writeFileSync(l.far("seen/a"), "written there\n");
  assert.equal(l.ok("diff", "c"), "M\ta");
  child.stdin.end();
  assert.equal(await ended, 0);
  assert.ok(!mountTable().includes(l.far("seen")));
});

test("ctl talks to the server, and its memory limit holds", (t) => {
  const l = mounts(t, { ...FILES, big: "x".repeat(300000) });
  assert.equal(l.run("ctl", "status").status, 1);
  l.ok("serve", "start", "--memory", "100K");
  const status = () => JSON.parse(l.ok("ctl", "status"));
  assert.equal(status().limit, 102400);
  l.ok("new", ".", "--name", "c", "--lazy");
  assert.equal(readFileSync(join(l.work, "big"), "utf8").length, 300000);
  assert.ok(status().cached <= 102400, "a file over the limit is not kept");
  l.ok("ctl", "limit", "2M");
  assert.equal(status().limit, 2097152);
  assert.equal(readFileSync(join(l.work, "d/b"), "utf8"), "two\n");
  assert.ok(status().cached > 0);
  l.ok("ctl", "limit", "0");
  assert.equal(status().cached, 0);
  assert.equal(l.run("ctl", "nonsense").status, 2);
  const before = status().pid;
  l.ok("serve", "restart");
  assert.notEqual(status().pid, before);
  l.env.CHECKOUTS_MEMORY = "3M";
  l.ok("serve", "restart");
  assert.equal(status().limit, 3145728);
});

test("run --lazy runs a command in a mounted checkout and removes it", (t) => {
  const l = mounts(t);
  const out = l.ok(
    "run",
    "--lazy",
    "--",
    "sh",
    "-c",
    '{ /sbin/mount 2>/dev/null || cat /proc/self/mounts; } | grep " $PWD " && cat d/b && echo x > new',
  );
  assert.match(out, hasNfs ? /nfs.*\ntwo$/s : /fuse.*\ntwo$/s);
  assert.ok(!mountTable().includes(l.root));
  assert.deepEqual(
    readdirSync(join(l.root, "work")).filter((n) => !n.startsWith(".")),
    [],
  );
});

test("writes outlive a killed server, and the next command mounts again", (t) => {
  const l = mounts(t);
  l.ok("new", ".", "--name", "c", "--lazy");
  writeFileSync(join(l.work, "new"), "kept\n");
  writeFileSync(join(l.work, "a"), "changed\n");
  const { pid } = JSON.parse(l.ok("--json", "serve", "status"));
  process.kill(pid, "SIGKILL");
  // Nothing was held in the server: diff reads it from the private folder.
  assert.equal(l.ok("diff", "c"), "M\ta\nA\tnew");
  assert.equal(readFileSync(join(l.work, "new"), "utf8"), "kept\n");
  assert.notEqual(JSON.parse(l.ok("--json", "serve", "status")).pid, pid);
  writeFileSync(join(l.work, "after"), "x\n");
  assert.equal(l.ok("diff", "c"), "M\ta\nA\tafter\nA\tnew");
});

test("grep, glob and ls --idle leave a lazy checkout unmounted", (t) => {
  const l = mounts(t, { ...FILES, "d/c": "two again\n" });
  l.ok("new", ".", "--name", "c", "--lazy");
  writeFileSync(join(l.work, "new"), "two more\n");
  rmSync(join(l.work, "d/c"));
  l.ok("serve", "stop");
  assert.equal(l.ok("grep", "two", "c"), "d/b:1:two\nnew:1:two more");
  assert.deepEqual(JSON.parse(l.ok("--json", "grep", "more", "c")).matches, [
    { path: "new", line: 1, text: "two more" },
  ]);
  assert.equal(l.run("grep", "nowhere", "c").status, 0);
  assert.equal(l.ok("glob", "*", "c", "--type", "file"), "a\nd/b\nnew");
  assert.equal(l.ok("glob", "*", "c", "--type", "file", "--mtime", "--limit", "1"), "new");
  assert.equal(l.ok("ls", "--idle", "1h"), "");
  assert.ok(!mountTable().includes(l.work), "searching mounted it");
});

test("share shows a checkout to another machine, and the server refuses its writes", async (t) => {
  const l = await linked(t);
  l.ok("new", ".", "--name", "c");
  const share = async (...extra) => {
    const at = l.far(`seen${extra.join("")}`);
    const child = spawn(BIN, ["share", "c", `box:${at}`, ...extra], {
      cwd: l.src,
      env: l.env,
      stdio: ["pipe", "pipe", "pipe"],
    });
    l.cleanup.push(() => child.kill());
    let said = "";
    child.stderr.on("data", (d) => (said += d));
    const ended = new Promise((done) => child.on("exit", done));
    await new Promise((done, failed) => {
      child.stdout.on("data", (d) => String(d).includes("mounted") && done());
      child.on("exit", (code) => failed(new Error(`ended with ${code}: ${said}`)));
    });
    return { at, stop: () => (child.stdin.end(), ended) };
  };
  const ro = await share();
  assert.equal(readFileSync(join(ro.at, "d/b"), "utf8"), "two\n");
  assert.throws(() => writeFileSync(join(ro.at, "a"), "x"), /EROFS/);
  assert.equal(await ro.stop(), 0);
  const rw = await share("--rw");
  writeFileSync(join(rw.at, "a"), "written there\n");
  assert.equal(l.ok("diff", "c"), "M\ta");
  assert.equal(await rw.stop(), 0);

  // Not only the mount option: a client that asks to write is refused too.
  if (!hasNfs) return;
  const { port } = JSON.parse(l.ok("--json", "serve", "status"));
  writeFileSync(join(l.root, "state", "serve", "tickets", "abc"), "ro:c");
  mkdirSync(l.at);
  const options = `vers=3,tcp,port=${port},mountport=${port},noresvport,locallocks,soft,retrycnt=0`;
  execFileSync("/sbin/mount_nfs", ["-o", options, "127.0.0.1:/c/abc", l.at]);
  assert.equal(l.read("a"), "written there\n");
  assert.throws(() => writeFileSync(join(l.at, "a"), "x"), /EROFS|EACCES|Read-only file system/);
  assert.throws(() => rmSync(join(l.at, "a")), /EROFS|EACCES|Read-only file system/);
  assert.equal(readFileSync(join(l.work, "a"), "utf8"), "written there\n");
});

test("share goes by another port when the one picked cannot be had there", async (t) => {
  const l = await linked(t);
  l.ok("new", ".", "--name", "c");
  // The first port asked for is taken by a socket that does not listen, as one
  // a connection left from: on 127.0.0.1 only, so `::1` can still be had.
  const taken = join(l.root, "taken");
  const real = join(l.root, "bin", "ssh.real");
  renameSync(join(l.root, "bin", "ssh"), real);
  writeFileSync(
    join(l.root, "bin", "ssh"),
    `#!/bin/sh
for a in "$@"; do
  case "$a" in *:127.0.0.1:*)
    spec=\${a#127.0.0.1:}; port=\${spec%%:*}
    [ -e ${taken} ] || {
      perl -MSocket -e 'socket(S, PF_INET, SOCK_STREAM, 0) && bind(S, sockaddr_in($ARGV[0], inet_aton("127.0.0.1"))) or die; open(F, ">", $ARGV[1]); print F $ARGV[0]; close F; sleep 60' $port ${taken} </dev/null >/dev/null 2>&1 &
      while [ ! -s ${taken} ]; do sleep 0.05; done
    };;
  esac
done
exec ${real} "$@"
`,
    { mode: 0o755 },
  );
  l.cleanup.push(() => spawnSync("pkill", ["-f", taken]));
  const at = l.far("seen");
  const child = spawn(BIN, ["share", "c", `box:${at}`], { cwd: l.src, env: l.env });
  l.cleanup.push(() => child.kill());
  let said = "";
  child.stderr.on("data", (d) => (said += d));
  await new Promise((done, failed) => {
    child.stdout.on("data", (d) => String(d).includes("mounted") && done());
    child.on("exit", (code) => failed(new Error(`ended with ${code}: ${said}`)));
  });
  assert.ok(existsSync(taken), "no port was taken, so nothing was tried");
  assert.equal(readFileSync(join(at, "d/b"), "utf8"), "two\n");
  const ended = new Promise((done) => child.on("exit", done));
  child.stdin.end();
  assert.equal(await ended, 0, said);
});

const BIG = {
  "node_modules/p/i.js": "1\n",
  "node_modules/p/cert.pem": "public\n",
  ".gitignore": "node_modules/\ndata/\n",
};

test("new mounts a Git folder without copying anything, and --copy copies", (t) => {
  const l = mounts(t, { ...FILES, ...BIG });
  l.put("data/big", "0123456789\n");
  l.ok("new", ".", "--name", "c", "--with", "data");
  assert.match(mountTable(), new RegExp(` on ${l.work} `));
  // Nothing was copied: not the files, not the packages, not what was asked for.
  const upper = join(l.root, "state", "c", "upper");
  assert.ok(!existsSync(join(upper, "a")));
  assert.ok(!existsSync(join(upper, "data/big")));
  assert.ok(!existsSync(join(upper, "node_modules/p")));
  assert.deepEqual(readdirSync(join(l.work, "node_modules/p")).sort(), ["cert.pem", "i.js"]);
  assert.equal(readFileSync(join(l.work, "data/big"), "utf8"), "0123456789\n");

  // What is written there stays in the checkout.
  writeFileSync(join(l.work, "node_modules/p/i.js"), "2\n");
  writeFileSync(join(l.work, "node_modules/p/new.js"), "n\n");
  rmSync(join(l.work, "node_modules/p/cert.pem"));
  renameSync(join(l.work, "data"), join(l.work, "data2"));
  assert.equal(l.has("node_modules/p/i.js"), "1\n");
  assert.equal(l.has("node_modules/p/cert.pem"), "public\n");
  assert.equal(l.has("data/big"), "0123456789\n");
  assert.deepEqual(readdirSync(join(l.work, "node_modules/p")).sort(), ["i.js", "new.js"]);
  assert.equal(readFileSync(join(l.work, "data2/big"), "utf8"), "0123456789\n");
  assert.ok(!existsSync(join(l.work, "data")));
  rmSync(join(l.work, "node_modules"), { recursive: true });
  assert.ok(!existsSync(join(l.work, "node_modules")));
  assert.equal(l.has("node_modules/p/i.js"), "1\n");

  l.ok("new", ".", "--name", "d", "--copy");
  const copy = join(l.root, "work", "d");
  assert.ok(!mountTable().includes(` on ${copy} `));
  assert.equal(readFileSync(join(copy, "node_modules/p/i.js"), "utf8"), "1\n");
  assert.equal(l.run("new", ".", "--copy", "--lazy").status, 2);
});

test("what a mounted checkout borrows keeps secrets and hidden paths out", (t) => {
  const l = mounts(t, { ...FILES, ...BIG, ".checkout-rules": "hidden *.bin\n" });
  l.put("node_modules/p/x.bin", "b");
  l.put("data/.env", "KEY=1\n");
  l.put("data/ok", "ok\n");
  l.ok("new", ".", "--name", "c", "--with", "data");
  assert.deepEqual(readdirSync(join(l.work, "node_modules/p")), ["i.js"]);
  assert.deepEqual(readdirSync(join(l.work, "data")), ["ok"]);
  assert.throws(() => readFileSync(join(l.work, "data/.env")), /ENOENT/);
});

test("a folder without Git opens as a copy, and so does one that cannot be mounted", (t) => {
  const plain = mounts(t, FILES, false);
  plain.ok("new", ".", "--name", "c");
  assert.ok(!mountTable().includes(` on ${plain.work} `));
  assert.equal(readFileSync(join(plain.work, "a"), "utf8"), "hello\n");

  // The path of this state folder is too long for the server's socket.
  const l = mounts(t, { ...FILES, ...BIG });
  l.env.CHECKOUTS_STATE = join(l.root, "s".repeat(100));
  const made = l.run("new", ".", "--name", "c");
  assert.equal(made.status, 0, made.stderr);
  assert.match(made.stderr, /copying the files instead/);
  assert.equal(readFileSync(join(l.work, "a"), "utf8"), "hello\n");
  assert.equal(l.run("new", ".", "--name", "d", "--lazy").status, 1);
});

const hasFuse = existsSync("/dev/fuse");
// How a file of macOS's own, `._X`, starts: AppleDouble.
const DOUBLE = Buffer.concat([Buffer.from([0, 5, 0x16, 7, 0, 2, 0, 0]), Buffer.alloc(24)]);

test(
  "mount --proto fuse serves a checkout that reads and writes like a folder",
  { skip: !hasFuse },
  (t) => {
    const l = mounts(t, {
      ...FILES,
      ".gitignore": "node_modules/\n",
      "node_modules/p/i.js": "1\n",
    });
    l.ok("new", ".", "--name", "c", "--copy");
    l.ok("mount", "c", l.at, "--proto", "fuse");
    const at = (p) => join(l.at, p);
    const under = (p) => readFileSync(join(l.work, p), "utf8");
    assert.match(
      readFileSync("/proc/self/mounts", "utf8"),
      new RegExp(` ${l.at} fuse\\.checkout `),
    );
    assert.deepEqual(readdirSync(l.at).sort(), [".git", ".gitignore", "a", "d", "node_modules"]);
    assert.equal(l.read("d/b"), "two\n");
    writeFileSync(at("d/._b"), DOUBLE);
    assert.deepEqual(readdirSync(at("d")), ["b"]);
    assert.ok(readFileSync(at("d/._b")).equals(DOUBLE));

    writeFileSync(at("a"), "more\n", { flag: "a" });
    assert.equal(under("a"), "hello\nmore\n");
    const big = Buffer.alloc(3_000_000, "abcdefgh");
    writeFileSync(at("big"), big);
    assert.ok(readFileSync(join(l.work, "big")).equals(big));
    assert.ok(readFileSync(at("big")).equals(big));
    truncateSync(at("big"), 5);
    assert.equal(under("big"), "abcde");
    mkdirSync(at("e/f"), { recursive: true });
    writeFileSync(at("e/f/g"), "g\n");
    renameSync(at("e"), at("h"));
    assert.equal(under("h/f/g"), "g\n");
    symlinkSync("d/b", at("s"));
    assert.equal(readlinkSync(at("s")), "d/b");
    assert.equal(l.read("s"), "two\n");
    chmodSync(at("a"), 0o755);
    assert.equal(statSync(join(l.work, "a")).mode & 0o777, 0o755);
    const then = new Date("2001-02-03T04:05:06Z");
    utimesSync(at("a"), then, then);
    assert.equal(statSync(join(l.work, "a")).mtimeMs, then.getTime());
    rmSync(at("h"), { recursive: true });
    assert.ok(!existsSync(join(l.work, "h")));
    assert.throws(() => rmdirSync(at("d")), /ENOTEMPTY/);
    // Many names, more than one reply holds.
    mkdirSync(at("many"));
    for (let i = 0; i < 500; i++) writeFileSync(at(`many/file-with-a-rather-long-name-${i}`), "");
    assert.equal(readdirSync(at("many")).length, 500);
    assert.equal(
      execFileSync("git", ["status", "--short", "d"], { cwd: l.at, encoding: "utf8" }),
      "",
    );

    l.ok("unmount", l.at);
    assert.deepEqual(readdirSync(l.at), []);
  },
);

test("serve --proto says how later mounts are made", { skip: !hasFuse }, (t) => {
  const l = mounts(t, FILES);
  assert.match(l.run("serve", "start", "--proto", "webdav").stderr, /nfs, fuse or smb/);
  l.ok("serve", "start", "--proto", "fuse");
  l.ok("new", ".", "--name", "c", "--copy");
  l.ok("mount", "c", l.at);
  assert.match(readFileSync("/proc/self/mounts", "utf8"), new RegExp(` ${l.at} fuse\\.checkout `));
});

test(
  "fuse shows a lazy checkout and a snapshot, and writes no snapshot",
  { skip: !hasFuse },
  (t) => {
    const l = mounts(t);
    l.ok("new", ".", "--name", "c");
    writeFileSync(join(l.work, "a"), "changed\n");
    l.ok("snap", "c");
    l.ok("mount", "snap:1", l.at, "--proto", "fuse");
    assert.equal(l.read("a"), "changed\n");
    assert.equal(l.read("d/b"), "two\n");
    assert.throws(() => writeFileSync(join(l.at, "a"), "x"), /EROFS|Read-only/);
    l.ok("serve", "stop");
    assert.ok(!readFileSync("/proc/self/mounts", "utf8").includes(l.at), "stop unmounts it too");
  },
);

test("smb serves a checkout to smbclient, with a password", { skip: !hasSmb }, async (t) => {
  const l = lab(t, FILES);
  l.ok("new", ".", "--name", "c", "--copy");
  symlinkSync("/etc", join(l.work, "out"));
  const run = await smb(l, "c");
  const under = (p) => join(l.work, p);
  const ok = (commands, flags) => {
    const r = run(commands, undefined, flags);
    assert.equal(r.status, 0, `${commands}: ${r.stdout}${r.stderr}`);
    return r.stdout;
  };

  assert.notEqual(run("ls", "wrong").status, 0, "a wrong password gets in");
  assert.match(ok("ls"), /^\s+a\s.*\n/m);
  assert.doesNotMatch(ok("ls"), /\sout\s/, "a link that leaves the checkout is shown");
  assert.notEqual(run("get out\\hostname h").status, 0, "a link is followed");
  ok("get d\\b got");
  assert.equal(readFileSync(join(l.root, "got"), "utf8"), "two\n");

  const big = Buffer.alloc(3_000_000, "abcdefgh");
  writeFileSync(join(l.root, "big"), big);
  ok("put big big; mkdir e; put big e\\f; rename e g");
  assert.ok(readFileSync(under("big")).equals(big));
  assert.ok(readFileSync(under("g/f")).equals(big));
  ok("get big back");
  assert.ok(readFileSync(join(l.root, "back")).equals(big));
  ok("del g\\f; rmdir g; del big");
  assert.ok(!existsSync(under("g")));
  assert.ok(!existsSync(under("big")));
  assert.notEqual(run("rmdir d; ls d").stdout.indexOf("b"), -1, "a folder with files went");
  // The messages may be signed, and the server signs what it answers.
  ok("get a signed", ["--client-protection=sign"]);
  assert.equal(readFileSync(join(l.root, "signed"), "utf8"), "hello\n");
});

test("smb gives a lazy checkout, and writes no snapshot", { skip: !hasSmb }, async (t) => {
  const l = lab(t, FILES);
  l.ok("new", ".", "--name", "c", "--lazy");
  l.ok("snap", "c");
  const live = await smb(l, "c");
  assert.equal(live("get d\\b lazy").status, 0);
  assert.equal(readFileSync(join(l.root, "lazy"), "utf8"), "two\n");
  const snap = await smb(l, "snap:1");
  assert.equal(snap("get a from-snap").status, 0);
  writeFileSync(join(l.root, "new"), "x");
  assert.match(snap("put new a").stdout, /NT_STATUS_MEDIA_WRITE_PROTECTED/);
  assert.match(snap("del a").stdout, /NT_STATUS_/);
  assert.equal(snap("get a again").status, 0);
});

test(
  "ctl reaches a fuse mount, and it mounts again after the server dies",
  { skip: !hasFuse },
  (t) => {
    const l = mounts(t);
    l.ok("new", ".", "--name", "c", "--copy");
    l.ok("mount", "c", l.at, "--proto", "fuse");
    assert.equal(l.read("a"), "hello\n");
    const status = () => JSON.parse(l.ok("--json", "ctl", "status"));
    assert.deepEqual(status().exports, ["c"]);
    l.ok("ctl", "limit", "1M");
    assert.equal(status().limit, 1048576);
    // What the kernel keeps of a file goes once it is seen to have changed.
    writeFileSync(join(l.work, "a"), "changed beside the mount\n");
    execFileSync("sleep", ["1.2"]);
    assert.equal(l.read("a"), "changed beside the mount\n");
    process.kill(status().pid, "SIGKILL");
    // A file not read yet: what was read, the kernel may still hold.
    assert.throws(() => l.read("d/b"), /ENOTCONN|ECONNABORTED|not connected/);
    l.ok("unmount", l.at);
    l.ok("mount", "c", l.at, "--proto", "fuse");
    assert.equal(l.read("a"), "changed beside the mount\n");
    l.ok("ctl", "drop", "c");
    assert.deepEqual(status().exports, []);
    assert.throws(() => l.read("d/b"));
    l.ok("unmount", l.at);
  },
);

test("a first read of many folders gives every file its own content", (t) => {
  // Some files are alike: one blob, asked for under several names.
  const files = {};
  for (let d = 0; d < 30; d++) {
    for (let f = 0; f < 80; f++) files[`src/d${d}/f${f}`] = `${d % 7} ${f}\n`;
  }
  const l = mounts(t, files);
  l.ok("new", ".", "--name", "c", "--lazy");
  for (const [path, text] of Object.entries(files)) {
    assert.equal(readFileSync(join(l.work, path), "utf8"), text, path);
  }
});

const sleep = (ms) => execFileSync("sleep", [String(ms / 1000)]);

/** A server holding writes, with `c` mounted, and the disk file behind `name`. */
function holding(t, proto, options = ["--write-memory", "8M"]) {
  const l = mounts(t);
  l.ok("new", ".", "--name", "c", "--copy");
  l.ok("serve", "start", ...options);
  l.ok("mount", "c", l.at, "--proto", proto);
  const disk = (p) => readFileSync(join(l.work, p), "utf8");
  const kill = () => process.kill(JSON.parse(l.ok("--json", "serve", "status")).pid, "SIGKILL");
  return { l, disk, kill, at: (p) => join(l.at, p) };
}

test(
  "ovnfs memory zero preserves acknowledged writes across daemon death",
  { skip: !hasFuse },
  (t) => {
    const { l, disk, kill, at } = holding(t, "fuse", [
      "--ovnfs",
      "--memory",
      "0",
      "--blob-cache",
      "8M",
    ]);
    const fd = openSync(at("written"), "w");
    l.cleanup.push(() => closeSync(fd));
    writeSync(fd, "written\n");
    kill();
    assert.equal(disk("written"), "written\n");
    l.ok("unmount", l.at);
  },
);

test("held writes: fsync and close put them on disk, so a kill keeps them", needsNfs, (t) => {
  const { l, disk, kill, at } = holding(t, "nfs");
  const fd = openSync(at("synced"), "w");
  writeSync(fd, "synced\n");
  fsyncSync(fd);
  writeFileSync(at("closed"), "closed\n");
  kill();
  assert.equal(disk("synced"), "synced\n");
  assert.equal(disk("closed"), "closed\n");
  closeSync(fd);
  l.ok("unmount", l.at);
});

test(
  "held writes wait in memory, then go out on time, on a command and on stop",
  { skip: !hasFuse },
  (t) => {
    const { l, disk, at } = holding(t, "fuse");
    const open = (name) => {
      const fd = openSync(at(name), "w");
      l.cleanup.push(() => closeSync(fd));
      writeSync(fd, `${name}\n`);
      return fd;
    };
    open("later");
    assert.equal(disk("later"), "", "it was written through");
    sleep(6000);
    assert.equal(disk("later"), "later\n");
    open("asked");
    assert.equal(disk("asked"), "");
    assert.match(l.ok("diff", "c"), /asked/);
    assert.equal(disk("asked"), "asked\n", "a command did not get what was held");
    // A file read through the mount shows what is held of it.
    open("read");
    assert.equal(readFileSync(at("read"), "utf8"), "read\n");
    open("stopped");
    // The file is open, so the mount is in use: refused once, then forced.
    l.run("ctl", "stop");
    l.ok("ctl", "stop");
    assert.equal(disk("stopped"), "stopped\n");
    l.ok("unmount", l.at);
  },
);

test(
  "held writes are lost if the server is killed before they are asked for",
  { skip: !hasFuse },
  (t) => {
    const { l, disk, kill, at } = holding(t, "fuse");
    const fd = openSync(at("held"), "w");
    l.cleanup.push(() => closeSync(fd));
    writeSync(fd, "held\n");
    const sure = openSync(at("sure"), "w");
    l.cleanup.push(() => closeSync(sure));
    writeSync(sure, "sure\n");
    fsyncSync(sure);
    kill();
    assert.equal(disk("sure"), "sure\n");
    assert.equal(disk("held"), "");
    l.ok("unmount", l.at);
  },
);

// macOS makes and moves these files itself, and answers from a cache of names
// when a program writes one: they are written by hand only elsewhere.
const onMac = process.platform === "darwin";
const byHand = { skip: needsNfs.skip || onMac };

/** A lab whose source tracks a `._` file of its own, with checkout `c`. */
function sided(t) {
  const l = mounts(t);
  writeFileSync(join(l.src, "._a"), DOUBLE);
  l.git("add", "-A");
  l.git("commit", "-qm", "its own ._ file");
  l.ok("new", ".", "--name", "c");
  assert.match(mountTable(), new RegExp(` on ${l.work} `));
  return l;
}

test("the ._ files of macOS work by name and are not files of the checkout", byHand, (t) => {
  const l = sided(t);
  const at = (p) => join(l.work, p);
  const make = (p, what = DOUBLE) => writeFileSync(at(p), what);
  const list = (p) =>
    readdirSync(at(p))
      .filter((n) => n !== ".git")
      .sort();
  mkdirSync(at("n"));
  make("n/new.txt", "n\n");
  make("n/._new.txt");
  make("._d");
  // Its X was never here, or it is not AppleDouble: a file like any other.
  make("._solo");
  make("plain", "p\n");
  make("._plain", "not AppleDouble\n");
  assert.deepEqual(list("n"), ["new.txt"]);
  assert.deepEqual(list("."), ["._a", "._plain", "._solo", "a", "d", "n", "plain"]);
  assert.ok(readFileSync(at("n/._new.txt")).equals(DOUBLE));
  assert.doesNotMatch(l.ok("diff", "c"), /\._(new|d)\b/);

  // macOS renames `X` and then `._X`: between the two the latter has no `X`,
  // and must be where it was left, still not shown.
  renameSync(at("n/new.txt"), at("n/two.txt"));
  assert.deepEqual(list("n"), ["two.txt"]);
  renameSync(at("n/._new.txt"), at("n/._two.txt"));
  assert.ok(readFileSync(at("n/._two.txt")).equals(DOUBLE));
  // Over a file that has one of its own, which is the client's to remove.
  make("n/other", "o\n");
  make("n/._other");
  make("n/plain", "p\n");
  renameSync(at("n/plain"), at("n/other"));
  assert.ok(existsSync(at("n/._other")), "a rename removed a ._ file");
  // A client that never moves it leaves it behind, not shown.
  renameSync(at("n/other"), at("n/three"));
  assert.deepEqual(list("n"), ["three", "two.txt"]);
  // Still known after the server starts again, and not carried on.
  l.ok("serve", "stop");
  l.ok("snap", "c");
  assert.deepEqual(list("n"), ["three", "two.txt"]);
  l.ok("fork", "c", "e");
  assert.equal(readFileSync(join(l.root, "work/e/n/two.txt"), "utf8"), "n\n");
  assert.ok(!existsSync(join(l.root, "work/e/n/._two.txt")), "the fork has it");
  assert.ok(!existsSync(join(l.root, "work/e/n/._other")));
  assert.ok(!existsSync(join(l.root, "work/e/._d")));
  assert.ok(existsSync(join(l.root, "work/e/._a")));
  rmSync(at("n/three"));

  rmSync(at("n/two.txt"));
  assert.ok(!existsSync(at("n/._two.txt")), "the ._ file was left");
  // The one who removes X may write its attributes after.
  make("n/._two.txt");
  assert.deepEqual(list("n"), []);
  rmdirSync(at("n"));
  assert.ok(!existsSync(at("n")));
  rmSync(at("d"), { recursive: true });
  assert.ok(!existsSync(at("._d")));
});

test("git packs, repacks and checks in a mount with ._ files beside its packs", needsNfs, (t) => {
  const l = sided(t);
  const git = (...a) => {
    const r = spawnSync("git", ["-C", l.work, "-c", "user.name=x", "-c", "user.email=x@x", ...a], {
      encoding: "utf8",
    });
    assert.equal(r.status, 0, `${a[0]}: ${r.stderr}`);
    assert.doesNotMatch(r.stderr, /error|fatal/i, a[0]);
    return r.stdout;
  };
  const pack = join(l.work, ".git/objects/pack");
  // As macOS does beside every file a program writes, and does itself here.
  const beside = (dir) => {
    if (onMac) return;
    for (const name of readdirSync(dir)) {
      if (!name.startsWith("._")) writeFileSync(join(dir, `._${name}`), DOUBLE);
    }
  };
  for (let k = 0; k < 3; k++) {
    writeFileSync(join(l.work, `f${k}`), `n${k}\n`);
    git("add", `f${k}`);
    git("commit", "-qm", `c${k}`);
  }
  git("repack", "-a", "-d");
  beside(pack);
  beside(join(l.work, ".git/refs"));
  git("branch", "side");
  git("branch", "-a");
  git("for-each-ref");
  git("repack", "-a", "-d");
  beside(pack);
  git("gc", "-q");
  git("fsck");
  assert.match(git("log", "--oneline"), /c2/);
  git("status", "--short");
  assert.deepEqual(
    readdirSync(pack).filter((n) => n.startsWith("._")),
    [],
  );
});

test("smb does not list the ._ files a Mac writes there", { skip: !hasSmb }, async (t) => {
  const l = lab(t, FILES);
  l.ok("new", ".", "--name", "c", "--copy");
  const run = await smb(l, "c");
  writeFileSync(join(l.root, "side"), DOUBLE);
  const r = run("put side ._a; ls; get ._a back");
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.doesNotMatch(r.stdout, /\._a\s/);
  assert.ok(readFileSync(join(l.root, "back")).equals(DOUBLE));
});

test("extended attributes stay with a file that is moved or copied", { skip: !onMac }, (t) => {
  const l = mounts(t);
  l.ok("new", ".", "--name", "c", "--lazy");
  const sh = (line) => {
    const r = spawnSync("/bin/sh", ["-c", line], { cwd: l.work, encoding: "utf8" });
    assert.equal(r.status, 0, `${line}: ${r.stderr}`);
    return r.stdout;
  };
  // Each file's attributes of ours, without what the system adds.
  const ours = (file) =>
    sh(`/usr/bin/xattr ${file}`)
      .split("\n")
      .filter((n) => n.startsWith("user."));
  const value = (name, file) => sh(`/usr/bin/xattr -p ${name} ${file}`).trim();
  sh("echo hi > q && /usr/bin/xattr -w user.k v q && mv q r");
  assert.equal(value("user.k", "r"), "v");
  sh("cp r s");
  assert.equal(value("user.k", "s"), "v");
  sh("rm r s");
  sh("echo hi > f && /usr/bin/xattr -w user.k v f");
  sh("echo old > g && /usr/bin/xattr -w user.old w g && mv f g");
  assert.deepEqual(ours("g"), ["user.k"]);
  sh("echo 1 > p && /usr/bin/xattr -w user.k v p && echo 2 > o && mv o p");
  assert.deepEqual(ours("p"), []);
  sh("mkdir m && echo in > m/x && /usr/bin/xattr -w user.k d m");
  sh("/usr/bin/xattr -w user.k x m/x && mv m n");
  assert.equal(value("user.k", "n"), "d");
  assert.equal(value("user.k", "n/x"), "x");
  assert.deepEqual(
    sh("ls -A")
      .split("\n")
      .filter((n) => n.startsWith("._")),
    [],
  );
  // A fork has the files without them, as ovnfs's has.
  l.ok("fork", "c", "e");
  const forked = spawnSync("/usr/bin/xattr", [join(l.root, "work/e/g")], { encoding: "utf8" });
  assert.doesNotMatch(forked.stdout, /user\./);
});

test("what a mounted checkout borrows is seen 5 seconds after it changes", needsNfs, async (t) => {
  const l = mounts(t, { ...FILES, ...BIG });
  l.ok("new", ".", "--name", "c");
  const theirs = join(l.work, "node_modules/p/i.js");
  assert.equal(readFileSync(theirs, "utf8"), "1\n");
  // Changed beside the mount, as installing packages in the source does.
  l.put("node_modules/p/i.js", "changed\n");
  await new Promise((done) => setTimeout(done, 6000));
  assert.equal(readFileSync(theirs, "utf8"), "changed\n");
});

test("`open: copy` in the settings or a project's rules makes `new` copy", needsNfs, (t) => {
  const l = mounts(t);
  l.env.XDG_CONFIG_HOME = join(l.root, "config");
  mkdirSync(join(l.env.XDG_CONFIG_HOME, "checkouts"), { recursive: true });
  const settings = join(l.env.XDG_CONFIG_HOME, "checkouts/settings");
  const mounted = (name, ...more) => {
    l.ok("new", ".", "--name", name, ...more);
    return mountTable().includes(` on ${join(l.root, "work", name)} `);
  };
  writeFileSync(settings, "open: copy\n");
  assert.ok(!mounted("by-setting"));
  assert.ok(mounted("asked", "--lazy"));
  // The project's own line wins over the settings file.
  l.put(".checkout-rules", "open: mount\n");
  assert.ok(mounted("by-project"));
  l.put(".checkout-rules", "open: copy\n");
  writeFileSync(settings, "");
  assert.ok(!mounted("copy-by-project"));
  writeFileSync(settings, "open: yes\n");
  l.put(".checkout-rules", "");
  assert.match(l.run("new", ".", "--name", "bad").stderr, /open is `mount` or `copy`/);
});

test("a mounted checkout of many files says that a copy reads faster", needsNfs, (t) => {
  const many = Object.fromEntries(Array.from({ length: 5001 }, (_, i) => [`m/${i}`, ""]));
  const l = mounts(t, many);
  assert.match(l.run("new", ".", "--name", "c").stderr, /5001 tracked files: `--copy`/);
  assert.doesNotMatch(l.run("new", ".", "--name", "d", "--copy").stderr, /tracked files/);
});

test("what was mounted is mounted again when the server next starts", (t) => {
  const l = mounts(t);
  l.ok("new", ".", "--name", "own", "--lazy");
  l.ok("mount", "own", l.at);
  const own = join(l.root, "work/own");
  const is = (dir) => mountTable().includes(` on ${dir} `);
  const both = () => {
    assert.ok(is(l.at) && is(own), mountTable());
    assert.equal(l.read("a"), "hello\n");
  };
  l.ok("serve", "restart");
  both();
  // As after a restart of the machine: nothing is mounted until a server is.
  l.ok("serve", "stop");
  assert.ok(!is(l.at) && !is(own));
  l.ok("serve", "start");
  both();
  // A server that is killed leaves mounts that answer nothing.
  process.kill(JSON.parse(l.ok("--json", "serve", "status")).pid, "SIGKILL");
  l.ok("serve", "start");
  both();
  // `unmount` is for good, whether or not it is mounted just then.
  l.ok("serve", "stop");
  l.ok("unmount", l.at);
  l.ok("serve", "start");
  assert.ok(!is(l.at) && is(own), mountTable());
  l.ok("rm", "--force", "own");
  l.ok("serve", "restart");
  assert.ok(!is(own), mountTable());
});

/** One NFS or mount call, as a client on another machine would make it. The
 * answer is what follows the reply header, or null if the door was shut. */
function call(port, program, proc, args = Buffer.alloc(0)) {
  const words = (...n) => Buffer.from(new Uint32Array(n).buffer).swap32();
  const body = Buffer.concat([words(1, 0, 2, program, 3, proc, 0, 0, 0, 0), args]);
  return new Promise((done) => {
    const socket = connect(port, "127.0.0.1");
    let got = Buffer.alloc(0);
    socket.on("connect", () =>
      socket.write(Buffer.concat([words(0x80000000 + body.length), body])),
    );
    socket.on("data", (chunk) => {
      got = Buffer.concat([got, chunk]);
      if (got.length < 4 || got.length < 4 + (got.readUInt32BE(0) % 0x80000000)) return;
      socket.destroy();
      done(got.subarray(4 + 24));
    });
    socket.on("error", () => done(null));
    socket.on("close", () => done(null));
  });
}

/** What a mount asks for first: the handle of the folder `path`. */
function askMount(port, path) {
  const name = Buffer.alloc(Math.ceil(path.length / 4) * 4);
  name.write(path);
  const length = Buffer.alloc(4);
  length.writeUInt32BE(path.length);
  return call(port, 100005, 1, Buffer.concat([length, name]));
}

test("serve --listen lets in only the machines named, each mount by a ticket", async (t) => {
  const l = lab(t, { a: "a\n" });
  l.ok("new", ".", "--name", "c", "--copy");
  l.ok("serve", "start");
  assert.match(l.run("ticket", "c").stderr, /answers only this machine/);
  const open = ["--listen", "127.0.0.1:0"];
  assert.match(l.run("serve", "start", ...open, "--allow", "127.0.0.1").stderr, /running already/);
  assert.match(l.run("serve", "restart", ...open).stderr, /--allow IP/);
  assert.match(l.run("serve", "restart", "--allow", "127.0.0.1").stderr, /goes with --listen/);
  const status = () => JSON.parse(l.ok("--json", "serve", "status"));
  const port = () => Number(status().listen.split(":")[1]);

  l.ok("serve", "restart", ...open, "--allow", "192.0.2.1");
  assert.equal(status().allow, "192.0.2.1");
  assert.equal(await askMount(port(), "/c/none"), null, "an address not listed was let in");
  assert.match(l.ok("serve", "logs"), /turned away an address not on the list: 127\.0\.0\.1/);

  l.ok("serve", "restart", ...open, "--allow", "192.0.2.1", "--allow", "127.0.0.1");
  const command = l.ok("ticket", "c");
  assert.match(command, /mount -t nfs -o \S*addr=127\.0\.0\.1,/);
  assert.match(command, /mount -t nfs4 -o \S*addr=127\.0\.0\.1,/);
  const path = command.match(/:(\/c\/\w+) FOLDER/)[1];
  assert.match(command, new RegExp(`mount_nfs -o \\S*port=${port()},`));
  assert.equal((await askMount(port(), "/c/wrong")).readUInt32BE(0), 13, "no ticket, no mount");
  assert.equal((await askMount(port(), path)).readUInt32BE(0), 0);
  assert.equal((await askMount(port(), path)).readUInt32BE(0), 13, "a ticket works once");
  l.ok("serve", "restart");
  assert.equal(status().listen, "", "it is open to others only when asked");

  // Only where the test machine is nobody's: the others can reach this port.
  if (process.platform !== "linux") return;
  const wide = l.run("serve", "restart", "--listen", "0.0.0.0:0", "--allow", "127.0.0.1");
  assert.match(wide.stderr, /warning: NFS has no passwords/);
  l.ok("serve", "stop");
});

/** `launchctl` and `systemctl` that only write down what they were told. */
function standIn(l, name) {
  const bin = join(l.root, `bin-${name}`);
  mkdirSync(bin);
  const log = join(bin, "told");
  writeFileSync(join(bin, name), `#!/bin/sh\necho "$@" >> "${log}"\n`, { mode: 0o755 });
  const env = { ...l.env, HOME: join(l.root, "home"), PATH: `${bin}:${process.env.PATH}` };
  delete env.XDG_CONFIG_HOME;
  const run = (...a) => spawnSync(BIN, a, { cwd: l.src, encoding: "utf8", env });
  return { env, run, told: () => readFileSync(log, "utf8").trim().split("\n") };
}

const running = (l) => {
  const r = l.run("--json", "serve", "status");
  return r.status === 0 ? JSON.parse(r.stdout) : null;
};

async function until(what, check) {
  for (let i = 0; i < 200; i++) {
    const found = check();
    if (found) return found;
    await new Promise((done) => setTimeout(done, 100));
  }
  assert.fail(`timed out: ${what}`);
}

test("a command starts a server that died under a mount", (t) => {
  const l = mounts(t);
  l.ok("new", ".", "--name", "c", "--copy");
  l.ok("mount", "c", l.at);
  const first = running(l).pid;
  process.kill(first, "SIGKILL");
  l.ok("ls");
  assert.notEqual(running(l)?.pid, first);
  assert.equal(l.read("a"), "hello\n");
  l.ok("serve", "stop");
  l.ok("ls");
  assert.equal(running(l), null, "a server stopped on purpose was started");
});

// A server answers before the start that launched it has put every mount back,
// so what takes a mount off waits for that start, which holds `start.lock`.
for (const verb of [["serve", "stop"], ["unmount"]])
  test(`${verb.join(" ")} waits for a start that is under way`, async (t) => {
    const l = mounts(t);
    l.ok("new", ".", "--name", "c", "--copy");
    l.ok("mount", "c", l.at);
    const lock = join(l.root, "state", "serve", "start.lock");
    const held = join(l.root, "held");
    const holder = spawn(
      "perl",
      [
        "-MFcntl=:flock",
        "-e",
        'open(F, ">>", $ARGV[0]) && flock(F, LOCK_EX) or die; open(H, ">", $ARGV[1]); close H; sleep 2',
        lock,
        held,
      ],
      { stdio: "inherit" },
    );
    l.cleanup.push(() => holder.kill("SIGKILL"));
    await until("the lock was not taken", () => existsSync(held));
    const from = Date.now();
    l.ok(...verb, ...(verb[0] === "unmount" ? [l.at] : []));
    assert.ok(Date.now() - from > 1500, `it did not wait: ${Date.now() - from} ms`);
  });

test("a mount in use is refused with who holds it", async (t) => {
  const l = mounts(t);
  l.ok("new", ".", "--name", "c", "--copy");
  l.ok("mount", "c", l.at);
  const holder = spawn("sleep", ["30"], { cwd: l.at, stdio: "ignore" });
  l.cleanup.push(() => holder.kill("SIGKILL"));
  await new Promise((done) => holder.once("spawn", done));
  const said = l.run("serve", "stop");
  assert.equal(said.status, 1);
  assert.match(said.stderr, new RegExp(`is in use, held by sleep \\(${holder.pid}\\)`));
  holder.kill("SIGKILL");
  await new Promise((done) => holder.once("exit", done));
});

for (const tool of ["launchctl", "systemctl"]) {
  // On a Mac the real launchctl is always on the PATH, and is the one meant.
  const skip = tool === "systemctl" && process.platform === "darwin";
  test(`serve install has ${tool} keep a watcher that restarts the server`, { skip }, async (t) => {
    const l = mounts(t);
    const s = standIn(l, tool);
    l.ok("new", ".", "--name", "c", "--copy");
    l.ok("mount", "c", l.at);
    const done = s.run("serve", "install");
    assert.equal(done.status, 0, done.stderr);
    const file = done.stdout.trim().split(", by ")[1];
    assert.ok(file.startsWith(join(l.root, "home")), file);
    const unit = readFileSync(file, "utf8");
    assert.match(
      s.told().join("\n"),
      tool === "launchctl" ? /^bootstrap gui\/\d+ / : /--user enable --now/,
    );

    // Run what the unit says, as the system would.
    const words =
      tool === "launchctl"
        ? [
            ...unit
              .split("<array>")[1]
              .split("</array>")[0]
              .matchAll(/<string>(.*)<\/string>/g),
          ].map((m) => m[1])
        : [...unit.match(/^ExecStart=(.*)$/m)[1].matchAll(/"([^"]*)"/g)].map((m) => m[1]);
    const keeper = spawn(words[0], words.slice(1), { env: s.env, stdio: "ignore" });
    l.cleanup.push(() => keeper.kill("SIGKILL"));

    const first = running(l).pid;
    process.kill(first, "SIGKILL");
    await until("the watcher did not restart it", () => {
      const now = running(l);
      return now && now.pid !== first;
    });
    // Read by another process: reading here would hold up the whole test.
    // Not by reading: a read before it is back waits out the dead mount. The new
    // server has the export once it has been mounted from again.
    await until("the mount did not come back", () => running(l)?.exports.includes("c"));
    assert.equal(l.read("a"), "hello\n");
    l.ok("serve", "stop");
    await new Promise((done) => setTimeout(done, 3000));
    assert.equal(running(l), null, "the watcher undid serve stop");

    assert.equal(s.run("serve", "uninstall").status, 0);
    assert.ok(!existsSync(file));
    assert.match(s.told().join("\n"), tool === "launchctl" ? /^bootout /m : /--user disable --now/);
  });
}

// A user's own systemd, where there is one to talk to: `systemctl --user`.
const hasSystemd = spawnSync("systemctl", ["--user", "show-environment"]).status === 0;

test(
  "serve install has a real systemd keep the server, and it goes with its state",
  { skip: !hasSystemd },
  async (t) => {
    const l = mounts(t);
    const systemctl = (...a) =>
      spawnSync("systemctl", ["--user", ...a], { encoding: "utf8" }).stdout.trim();
    l.ok("new", ".", "--name", "c", "--copy");
    l.ok("mount", "c", l.at);
    const file = l.ok("serve", "install").split(", by ")[1];
    l.cleanup.push(() => l.run("serve", "uninstall"));
    const unit = file.split("/").pop();
    const keeper = () => Number(systemctl("show", "-p", "MainPID", "--value", unit));
    await until("systemd did not start the watcher", keeper);

    const first = running(l).pid;
    process.kill(first, "SIGKILL");
    await until("the watcher did not restart the server", () => {
      const now = running(l);
      return now && now.pid !== first && now.exports.includes("c");
    });
    assert.equal(l.read("a"), "hello\n");

    // The watcher itself is started again by systemd, and leaves the server be.
    const was = keeper();
    const server = running(l).pid;
    process.kill(was, "SIGKILL");
    await until("systemd did not restart the watcher", () => keeper() && keeper() !== was);
    assert.equal(running(l).pid, server);

    l.ok("serve", "stop");
    rmSync(l.env.CHECKOUTS_STATE, { recursive: true, force: true });
    await until("the unit is still there", () => !existsSync(file));
    await until("the watcher is still running", () => systemctl("is-active", unit) !== "active");
  },
);

const later = () => new Promise((done) => setTimeout(done, 100));

const gone = async (what, state) => {
  for (let i = 0; i < 300 && runningFor(state).length; i++) await later();
  assert.deepEqual(runningFor(state), [], what);
};

test("the server and a share end by themselves when their state folder goes", async (t) => {
  const l = lab(t, { a: "1\n" });
  l.ok("new", ".", "--name", "c", "--copy");
  l.ok("serve", "start");
  l.ok("share", "c");
  const state = l.env.CHECKOUTS_STATE;
  const server = JSON.parse(l.ok("--json", "serve", "status")).pid;
  // Both are seen, or their being gone later would show nothing.
  const seen = () =>
    [" serve run", " share-serve "].every((p) => runningFor(state).some((l) => l.includes(p)));
  for (let i = 0; i < 100 && !seen(); i++) await later();
  assert.ok(seen(), `the server and the share:\n${runningFor(state).join("\n")}`);
  rmSync(state, { recursive: true, force: true });
  await gone("still running without a state folder", state);
  // Asked of the system too, not only of the list of programs.
  assert.throws(() => process.kill(server, 0), { code: "ESRCH" });
  assert.ok(!existsSync(state), "made anew");
});

for (const tool of ["launchctl", "systemctl"]) {
  const skip = tool === "systemctl" && process.platform === "darwin";
  test(
    `the watcher takes itself out of ${tool} when its state folder goes`,
    { skip },
    async (t) => {
      const l = lab(t, { a: "1\n" });
      const s = standIn(l, tool);
      l.ok("new", ".", "--name", "c", "--copy");
      const done = s.run("serve", "install");
      assert.equal(done.status, 0, done.stderr);
      const file = done.stdout.trim().split(", by ")[1];
      const state = l.env.CHECKOUTS_STATE;
      const keeper = spawn(
        BIN,
        ["--state", state, "--mount", l.env.CHECKOUTS_DIR, "serve", "keep"],
        {
          env: s.env,
          stdio: "ignore",
        },
      );
      l.cleanup.push(() => keeper.kill("SIGKILL"));
      const ended = new Promise((done) => keeper.on("exit", done));
      await until("the watcher started no server", () => running(l));
      rmSync(state, { recursive: true, force: true });
      assert.equal(await ended, 0);
      await gone("still running without a state folder", state);
      assert.ok(!existsSync(file), "the system would start it again");
      assert.match(s.told().join("\n"), tool === "launchctl" ? /^bootout /m : /--user stop /);
      // Started once more, as a system that had not forgotten it would.
      const again = spawnSync(BIN, ["--state", state, "serve", "keep"], { env: s.env });
      assert.equal(again.status, 0);
      assert.ok(!existsSync(state), "made anew");
    },
  );
}

for (const how of ["is killed", "is restarted"]) {
  // A FUSE mount ends with its server, so only an NFS one keeps open files.
  test(`a file open in a mount stays open when the server ${how}`, needsNfs, (t) => {
    const l = lab(t, { "d/a": "first\nsecond\n" });
    const path = l.ok("new", ".", "--name", "c", "--lazy").split("\n")[1].trim();
    const reading = openSync(join(path, "d/a"), "r");
    const writing = openSync(join(path, "d/b"), "w");
    renameSync(join(path, "d"), join(path, "e"));
    writeSync(writing, "before\n");
    const was = JSON.parse(l.ok("--json", "serve", "status"));
    if (how === "is killed") {
      process.kill(was.pid, "SIGKILL");
      while (l.run("serve", "status").status === 0) {}
      l.ok("serve", "start");
    } else {
      l.ok("serve", "restart");
    }
    const now = JSON.parse(l.ok("--json", "serve", "status"));
    assert.notEqual(now.pid, was.pid);
    assert.equal(now.port, was.port);
    const got = Buffer.alloc(32);
    assert.equal(got.toString("utf8", 0, readSync(reading, got, 0, 32, 0)), "first\nsecond\n");
    writeSync(writing, "after\n");
    closeSync(writing);
    closeSync(reading);
    assert.equal(readFileSync(join(path, "e/b"), "utf8"), "before\nafter\n");
    // Stopped for good, nothing is kept of the handles.
    l.ok("serve", "stop");
    assert.equal(existsSync(join(l.env.CHECKOUTS_STATE, "serve/live")), false);
  });
}

test("a FUSE mount in use stops `stop` or `restart` the first time", { skip: !hasFuse }, (t) => {
  const l = lab(t, { "d/a": "kept\n" });
  l.ok("new", ".", "--name", "c", "--copy");
  const at = join(l.root, "at");
  l.ok("mount", "c", at, "--proto", "fuse");
  const pid = () => JSON.parse(l.ok("--json", "serve", "status")).pid;
  for (const how of ["restart", "stop"]) {
    const was = pid();
    const open = openSync(join(at, "d/a"), "r");
    const refused = l.run("serve", how);
    assert.equal(refused.status, 1, `${how}: ${refused.stderr}`);
    assert.match(refused.stderr, /is in use/);
    // What was open goes on being read, from the same server.
    const got = Buffer.alloc(8);
    assert.equal(got.toString("utf8", 0, readSync(open, got, 0, 8, 0)), "kept\n");
    assert.equal(pid(), was);
    // Asked again, it is forced, and what was open is lost.
    l.ok("serve", how);
    closeSync(open);
    if (how === "restart") assert.equal(readFileSync(join(at, "d/a"), "utf8"), "kept\n");
  }
  assert.ok(!mountTable().includes(at));
});

// Where there is no `mount_nfs`, Linux mounts NFS itself, for root only.
const asRoot =
  !hasNfs && process.platform === "linux" && spawnSync("sudo", ["-n", "true"]).status === 0;

test("mount --proto nfs works on a Linux with no mount_nfs, for root", { skip: !asRoot }, (t) => {
  const l = lab(t, { "d/a": "by nfs\n" });
  const sudo = (...a) =>
    spawnSync(
      "sudo",
      [
        "env",
        `CHECKOUTS_STATE=${l.env.CHECKOUTS_STATE}`,
        `CHECKOUTS_DIR=${l.env.CHECKOUTS_DIR}`,
        ...a,
      ],
      { cwd: l.src, encoding: "utf8" },
    );
  const at = join(l.root, "at");
  // What root made is root's to take away.
  l.cleanup.push(() => {
    sudo(BIN, "serve", "stop");
    sudo("rm", "-rf", l.env.CHECKOUTS_STATE, l.env.CHECKOUTS_DIR, at);
  });
  l.cleanup.reverse();
  assert.equal(sudo(BIN, "new", ".", "--name", "c", "--copy").status, 0);
  const done = sudo(BIN, "mount", "c", at, "--proto", "nfs");
  assert.equal(done.status, 0, done.stderr);
  assert.match(mountTable(), new RegExp(` on ${at} \\(nfs`));
  assert.equal(sudo("cat", join(at, "d/a")).stdout, "by nfs\n");
  assert.equal(sudo(BIN, "unmount", at).status, 0);
  assert.ok(!mountTable().includes(at));
});

test(
  "an NFS mount in use stops `serve stop` the first time and is forced the second",
  { skip: !hasNfs && !asRoot },
  (t) => {
    const l = lab(t, { "d/a": "kept\n" });
    // Where only root may mount, everything of this lab is root's.
    const run = (...args) =>
      asRoot
        ? spawnSync(
            "sudo",
            [
              "env",
              `CHECKOUTS_STATE=${l.env.CHECKOUTS_STATE}`,
              `CHECKOUTS_DIR=${l.env.CHECKOUTS_DIR}`,
              BIN,
              ...args,
            ],
            { cwd: l.src, encoding: "utf8" },
          )
        : l.run(...args);
    const at = join(l.root, "at");
    if (asRoot) {
      l.cleanup.push(() => {
        run("serve", "stop");
        run("serve", "stop");
        spawnSync("sudo", ["rm", "-rf", l.env.CHECKOUTS_STATE, l.env.CHECKOUTS_DIR, at]);
      });
    }
    assert.equal(run("new", ".", "--name", "c", "--copy").status, 0);
    const done = run("mount", "c", at, "--proto", "nfs");
    assert.equal(done.status, 0, done.stderr);
    const open = openSync(join(at, "d/a"), "r");
    let held = true;
    try {
      const refused = run("serve", "stop");
      assert.equal(refused.status, 1, refused.stderr);
      assert.match(refused.stderr, /is in use/);
      // Still mounted, by the same server.
      assert.equal(readFileSync(join(at, "d/a"), "utf8"), "kept\n");
      const forced = run("serve", "stop");
      // A Linux `umount -f` leaves a mount in use, with ovnfs too: it goes
      // once what was open is closed.
      if (process.platform === "linux") {
        assert.equal(forced.status, 1, forced.stderr);
        assert.match(forced.stderr, /busy/);
        closeSync(open);
        held = false;
        const after = run("serve", "stop");
        assert.equal(after.status, 0, after.stderr);
      } else assert.equal(forced.status, 0, forced.stderr);
    } finally {
      if (held) closeSync(open);
    }
    assert.ok(!mountTable().includes(at));
  },
);

test(
  "mount --proto smb serves the mount by SMB until it is unmounted",
  { skip: !hasSmb },
  async (t) => {
    const l = lab(t, { a: "by smb\n" });
    l.ok("new", ".", "--name", "c", "--copy");
    // A stand-in for `mount_smbfs` that reads the share with what it was given.
    const bin = join(l.root, "bin");
    mkdirSync(bin);
    const told = join(l.root, "told");
    writeFileSync(
      join(bin, "mount_smbfs"),
      `#!/bin/sh
echo "$2 $3" >"${told}"
at=\${2#//}; who=\${at%%@*}; at=\${at#*@}; host=\${at%%:*}; rest=\${at#*:}
exec smbclient "//$host/\${rest#*/}" -p "\${rest%%/*}" -U "\${who%%:*}%\${who#*:}" -c "get a ${join(l.root, "got")}"
`,
      { mode: 0o755 },
    );
    l.env.PATH = `${bin}:${l.env.PATH}`;
    const at = join(l.root, "at");
    l.ok("mount", "c", at, "--proto", "smb");
    assert.equal(readFileSync(join(l.root, "got"), "utf8"), "by smb\n");
    assert.match(readFileSync(told, "utf8"), /^\/\/checkout:\S+@127\.0\.0\.1:\d+\/c /);
    const server = () => runningFor(l.env.CHECKOUTS_STATE).filter((p) => p.includes(" smb c "));
    assert.equal(server().length, 1);
    l.ok("unmount", at);
    for (let i = 0; i < 100 && server().length; i++) await later();
    assert.deepEqual(server(), []);
  },
);

test("repeated opens notice tracked edits, rules and newly untracked files", needsNfs, (t) => {
  const l = lab(t, { "d/a": "base\n", "d/b": "old\n", other: "same\n" });
  const open = (name, ...args) => {
    l.ok("new", ".", "--name", name, "--lazy", ...args);
    return join(l.root, "work", name);
  };
  const first = open("first");
  const second = open("second");
  l.put("d/a", "new!\n");
  // First read after a same-size source change must use the frozen bytes.
  assert.equal(readFileSync(join(first, "d/a"), "utf8"), "base\n");
  assert.equal(readFileSync(join(second, "d/a"), "utf8"), "base\n");
  const third = open("third");
  assert.equal(readFileSync(join(third, "d/a"), "utf8"), "new!\n");
  assert.ok(!existsSync(join(open("filtered", "--rule", "hidden /d/b"), "d/b")));
  assert.equal(readFileSync(join(open("again"), "d/b"), "utf8"), "old\n");
  l.put("d/new", "untracked\n");
  l.put("d/.env", "private\n");
  const dirty = open("dirty");
  assert.equal(readFileSync(join(dirty, "d/new"), "utf8"), "untracked\n");
  assert.ok(!existsSync(join(dirty, "d/.env")));
  l.git("add", "d/new");
  l.put("extra", "root\n");
  const staged = open("staged");
  assert.equal(readFileSync(join(staged, "extra"), "utf8"), "root\n");
  assert.equal(
    execFileSync("git", ["-C", staged, "show", ":d/new"], { encoding: "utf8" }),
    "untracked\n",
  );
});

test("a YAML secret predicate stays distinct from a literal checkout rule", needsNfs, (t) => {
  const l = lab(t, {
    ".o2/ovnfs.yml": "rules: |\n  hidden secret\n",
    ".env": "private\n",
    secret: "ordinary\n",
  });
  l.ok("new", ".", "--name", "c", "--lazy");
  assert.ok(!existsSync(join(l.work, ".env")));
  assert.equal(readFileSync(join(l.work, "secret"), "utf8"), "ordinary\n");
  l.put(".checkout-rules", "hidden secret\n");
  l.ok("new", ".", "--name", "literal", "--lazy");
  assert.ok(!existsSync(join(l.root, "work/literal/secret")));
});
