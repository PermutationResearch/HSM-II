// The server and its mounts, with macOS's own NFS client. Build first:
//   blood build -o checkout && node --test serve.test.mjs
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import {
  chmodSync,
  existsSync,
  lstatSync,
  mkdirSync,
  readFileSync,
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
import { join } from "node:path";
import test from "node:test";
import { BIN, lab } from "./lab.mjs";

const FILES = { a: "hello\n", "d/b": "two\n" };

const mountTable = () => execFileSync("/sbin/mount", { encoding: "utf8" });

/** A lab whose server and mounts are gone before its folders are. */
export function mounts(t, files = FILES, git = true) {
  const l = lab(t, files, git);
  l.cleanup.push(() => {
    l.run("serve", "stop");
    for (const line of mountTable().split("\n")) {
      const at = line.split(" on ")[1]?.split(" (")[0];
      if (at?.startsWith(l.root)) spawnSync("/sbin/umount", ["-f", at]);
    }
    assert.ok(!mountTable().includes(l.root), "still mounted: not removing the folders");
  });
  l.at = join(l.root, "m");
  l.read = (p) => readFileSync(join(l.at, p), "utf8");
  return l;
}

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
  l.ok("new", ".", "--name", "c");
  l.ok("mount", "c", l.at);
  assert.match(mountTable(), new RegExp(`127\\.0\\.0\\.1:/c/\\S+ on ${l.at} \\(nfs`));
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
  l.ok("new", ".", "--name", "c");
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
