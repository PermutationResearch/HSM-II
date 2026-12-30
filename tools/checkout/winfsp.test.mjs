// WinFsp protocol and Windows drive-letter rules. Live drive mounting needs
// Windows and the WinFsp driver.

import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { connect } from "node:net";
import { once } from "node:events";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, lab } from "./lab.mjs";

async function client(t, path) {
  const socket = connect(path);
  t.after(() => socket.destroy());
  await once(socket, "connect");
  let got = Buffer.alloc(0);
  let wake = () => {};
  socket.on("data", (more) => {
    got = Buffer.concat([got, more]);
    wake();
  });
  return async (ask) => {
    const json = Buffer.from(JSON.stringify(ask));
    const head = Buffer.alloc(4);
    head.writeUInt32LE(json.length);
    socket.write(Buffer.concat([head, json]));
    while (got.length < 4 || got.length < 4 + got.readUInt32LE(0)) {
      await new Promise((done) => (wake = done));
    }
    const length = got.readUInt32LE(0);
    const reply = got.subarray(4, 4 + length).toString();
    got = got.subarray(4 + length);
    return reply;
  };
}

test("drive letters are accepted and other mount names are not", (t) => {
  const l = lab(t, { a: "hello\n" });
  l.ok("new", ".", "--name", "c", "--copy");
  const bad = l.run("mount", "c", "not-a-drive", "--proto", "winfsp");
  assert.notEqual(bad.status, 0);
  assert.match(bad.stderr, /WinFsp|drive|nfs, fuse or smb|winfsp/i);
  delete l.env.WSL_INTEROP;
  const drive = l.run("mount", "c", "O:", "--proto", "winfsp");
  assert.notEqual(drive.status, 0);
  assert.match(`${drive.stderr}${drive.stdout}`, /Windows|WinFsp|drive/i);
});

test("WinFsp protocol server answers stat, list, read and write", async (t) => {
  const l = lab(t, { a: "hello\n" });
  l.ok("new", ".", "--name", "c", "--copy");
  const child = spawn(BIN, ["win-fsp-serve", "c", "rw"], { cwd: l.src, env: l.env });
  t.after(() => child.kill());
  let errors = "";
  child.stderr.on("data", (chunk) => (errors += chunk));
  const sock = join(l.env.CHECKOUTS_STATE, "winfsp", "c.sock");
  const started = Date.now();
  while (Date.now() - started < 5000) {
    assert.equal(child.exitCode, null, errors);
    try {
      const call = await client(t, sock);
      const stat = JSON.parse(await call({ op: "stat", path: "a" }));
      assert.equal(stat.size, 6);
      const list = JSON.parse(await call({ op: "list", path: "" }));
      assert.ok(list.names.includes("a"));
      const text = JSON.parse(await call({ op: "read", path: "a", offset: 0 }));
      assert.equal(text, "hello\n");
      assert.deepEqual(JSON.parse(await call({ op: "create", path: "made" })), { ok: true });
      assert.deepEqual(JSON.parse(await call({ op: "write", path: "made", data: "written\n" })), {
        ok: true,
      });
      return;
    } catch (error) {
      if (error.code !== "ENOENT" && error.code !== "ECONNREFUSED") throw error;
      await new Promise((done) => setTimeout(done, 50));
    }
  }
  assert.fail("WinFsp protocol server did not answer");
});
