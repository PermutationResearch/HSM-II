// `smb`: SMB 3.1.1 encryption, locks and change notices, spoken to by Samba's
// `smbclient` and `smbtorture`.

import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import {
  appendFileSync,
  closeSync,
  existsSync,
  openSync,
  readFileSync,
  renameSync,
  unlinkSync,
  writeFileSync,
} from "node:fs";
import { connect } from "node:net";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, hasSmb, lab, mountTable, slam } from "./lab.mjs";

const hasTorture = spawnSync("smbtorture", ["--help"]).status === 0;

/** A copy `c` served by SMB, and what a Samba program needs to reach it. */
async function served(t) {
  const l = lab(t, { a: "hello\n", "d/b": "two\n" });
  l.ok("new", ".", "--name", "c", "--copy");
  const child = spawn(BIN, ["smb", "c"], { env: l.env, stdio: ["ignore", "pipe", "inherit"] });
  l.cleanup.push(() => child.kill());
  let out = "";
  await new Promise((done, failed) => {
    child.stdout.on("data", (d) => (out += d).includes("password") && done());
    child.on("exit", (code) => failed(new Error(`smb ended with ${code}`)));
  });
  const said = Object.fromEntries(
    out
      .trim()
      .split("\n")
      .map((x) => x.split(" ")),
  );
  const args = [
    `//127.0.0.1/${said.share}`,
    "-p",
    said.port,
    "-U",
    `${said.user}%${said.password}`,
  ];
  return { l, args, child, port: Number(said.port) };
}

test("a client that leaves at once does not end smb", async (t) => {
  const { child, port } = await served(t);
  await slam({ port, host: "127.0.0.1" });
  // SMB2 NEGOTIATE for 2.1, which is answered by whoever still serves.
  const head = Buffer.alloc(64);
  head.write("\xfeSMB", "latin1");
  head.writeUInt16LE(64, 4);
  const body = Buffer.alloc(38);
  body.writeUInt16LE(36, 0);
  body.writeUInt16LE(1, 2);
  body.writeUInt16LE(0x210, 36);
  const frame = Buffer.alloc(4);
  frame.writeUInt32BE(head.length + body.length);
  const reply = await new Promise((done, failed) => {
    const socket = connect(port, "127.0.0.1", () =>
      socket.write(Buffer.concat([frame, head, body])),
    );
    socket.once("data", (data) => (socket.destroy(), done(data)));
    socket.once("error", failed);
  });
  assert.equal(reply.subarray(4, 8).toString("latin1"), "\xfeSMB");
  assert.equal(child.exitCode, null);
});

test("smb speaks SMB 3.1.1, encrypted or signed", { skip: !hasSmb }, async (t) => {
  const { l, args } = await served(t);
  const run = (flags, commands) =>
    spawnSync("smbclient", [...args, ...flags, "-c", commands], {
      cwd: l.root,
      encoding: "utf8",
      timeout: 30_000,
    });
  // A client that requires encryption gets nowhere without it.
  const secret = run(["--client-protection=encrypt", "-d", "4"], "get a sealed; put sealed b");
  assert.equal(secret.status, 0, secret.stderr);
  assert.match(secret.stdout + secret.stderr, /negotiated dialect\[SMB3_11\]/);
  assert.equal(readFileSync(join(l.root, "sealed"), "utf8"), "hello\n");
  assert.equal(readFileSync(join(l.work, "b"), "utf8"), "hello\n");
  const signed = run(["--client-protection=sign"], "get d\\b signed");
  assert.equal(signed.status, 0, signed.stdout + signed.stderr);
  assert.equal(readFileSync(join(l.root, "signed"), "utf8"), "two\n");
  // An older client still gets SMB 2.1.
  const older = run(["-m", "SMB2_10"], "get a old");
  assert.equal(older.status, 0, older.stdout + older.stderr);
});

test("smb tells a watcher what changed in a folder", { skip: !hasSmb }, async (t) => {
  const { l, args } = await served(t);
  const watcher = spawn("stdbuf", ["-oL", "smbclient", ...args, "-c", "notify d"]);
  l.cleanup.push(() => watcher.kill());
  let said = "";
  watcher.stdout.on("data", (d) => (said += d));
  const until = async (what) => {
    for (let i = 0; i < 100 && !what.test(said); i++) await new Promise((r) => setTimeout(r, 100));
    assert.match(said, what);
  };
  // Not before the watch is in place.
  await new Promise((r) => setTimeout(r, 1500));
  writeFileSync(join(l.work, "d/new"), "n\n");
  await until(/0001 new/);
  execFileSync("rm", [join(l.work, "d/b")]);
  await until(/0002 b/);
});

test("smb passes smbtorture's lock and notify tests", { skip: !hasTorture }, async (t) => {
  const { l, args } = await served(t);
  const tests = [
    "lock.rw-shared",
    "lock.rw-exclusive",
    "lock.auto-unlock",
    "lock.stacking",
    "lock.contend",
    "lock.context",
    "lock.async",
    "lock.zerobyteread",
    "lock.valid-request",
    "lock.unlock",
    "lock.multiple-unlock",
    "lock.zerobytelength",
    "lock.cancel",
    "lock.cancel-tdis",
    "lock.cancel-logoff",
    "notify.valid-req",
    "notify.dir",
    "notify.basedir",
    "notify.rec",
    "notify.close",
  ];
  for (const name of tests) {
    const r = spawnSync("smbtorture", [...args, `smb2.${name}`], {
      cwd: l.root,
      encoding: "utf8",
      timeout: 60_000,
    });
    assert.match(r.stdout, /^success: /m, `${name}: ${r.stdout}${r.stderr}`);
  }
});

test(
  "a Mac mounts it with its own mount_smbfs and works in it",
  {
    skip: process.platform !== "darwin",
  },
  async (t) => {
    const l = lab(t, { a: "hello\n", "d/b": "two\n" });
    l.ok("new", ".", "--name", "c", "--copy");
    const at = join(l.root, "smb");
    l.ok("mount", "c", at, "--proto", "smb");
    t.after(() => l.run("unmount", at));
    assert.match(mountTable(), new RegExp(` on ${at} \\(smbfs`));
    assert.equal(readFileSync(join(at, "a"), "utf8"), "hello\n");
    assert.equal(readFileSync(join(at, "d/b"), "utf8"), "two\n");
    writeFileSync(join(at, "new"), "made\n");
    renameSync(join(at, "new"), join(at, "d/moved"));
    appendFileSync(join(at, "a"), "more\n");
    unlinkSync(join(at, "d/b"));
    // What is changed beside the server shows through the mount, though the
    // Mac holds a lease on the file it has open.
    const held = openSync(join(at, "d/moved"), "r");
    assert.equal(readFileSync(held, "utf8"), "made\n");
    writeFileSync(join(l.work, "d/moved"), "made beside\n");
    await new Promise((done) => setTimeout(done, 3000));
    assert.equal(readFileSync(join(at, "d/moved"), "utf8"), "made beside\n");
    closeSync(held);
    l.ok("unmount", at);
    assert.ok(!mountTable().includes(` on ${at} `), "still mounted");
    assert.equal(readFileSync(join(l.work, "d/moved"), "utf8"), "made beside\n");
    assert.equal(readFileSync(join(l.work, "a"), "utf8"), "hello\nmore\n");
    assert.ok(!existsSync(join(l.work, "d/b")));
  },
);
