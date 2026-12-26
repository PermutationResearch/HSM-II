// Guest kernel-client protocol: a userspace guest speaks the same frames the
// VMM relays from ovnfs.ko. Needs a built checkout. Live ovnfs.ko load still
// needs a guest kernel and a VMM with the MMIO doorbell.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { connect } from "node:net";
import { join } from "node:path";
import { test } from "node:test";
import { lab } from "./lab.mjs";

const ROOT = 1n;
const HELLO = 1;
const GETATTR = 4;
const LOOKUP = 6;
const READDIR = 7;
const READ = 9;
const WRITE = 10;
const CREATE = 12;
const UNLINK = 17;

function u16(n) {
  const b = Buffer.alloc(2);
  b.writeUInt16LE(n);
  return b;
}
function u32(n) {
  const b = Buffer.alloc(4);
  b.writeUInt32LE(n);
  return b;
}
function u64(n) {
  const b = Buffer.alloc(8);
  b.writeBigUInt64LE(BigInt(n));
  return b;
}

function request(op, id, body = Buffer.alloc(0)) {
  const head = Buffer.alloc(24);
  head.writeUInt16LE(op, 0);
  head.writeBigUInt64LE(BigInt(id), 16);
  return Buffer.concat([head, body]);
}

function client(t, path) {
  const socket = connect(path);
  t.after(() => socket.destroy());
  let got = Buffer.alloc(0);
  let wake = () => {};
  socket.on("data", (more) => {
    got = Buffer.concat([got, more]);
    wake();
  });
  return async (frame) => {
    const head = Buffer.alloc(4);
    head.writeUInt32LE(frame.length);
    socket.write(Buffer.concat([head, frame]));
    while (got.length < 4 || got.length < 4 + got.readUInt32LE(0)) {
      await new Promise((done) => (wake = done));
    }
    const length = got.readUInt32LE(0);
    const reply = Buffer.from(got.subarray(4, 4 + length));
    got = got.subarray(4 + length);
    return {
      error: reply.readUInt32LE(0),
      epoch: reply.readBigUInt64LE(8),
      body: reply.subarray(16),
    };
  };
}

function attrId(body) {
  return body.readBigUInt64LE(0);
}

async function shared(t, flags) {
  const l = lab(t, { a: "hello\n", "d/b": "inside\n" });
  l.ok("new", ".", "--name", "c", "--copy");
  const path = l.ok("share", "c", "--kernel", ...flags);
  l.cleanup.push(() => l.run("serve", "stop"));
  return { l, path, call: client(t, path) };
}

test("kernel share: HELLO, LOOKUP, READ and READDIR from a userspace guest", async (t) => {
  const { path, call } = await shared(t, []);
  assert.ok(path.endsWith("/shares/kernel/c.sock"), path);
  const hello = await call(request(HELLO, 0, Buffer.concat([u32(1), u32(0)])));
  assert.equal(hello.error, 0);
  assert.equal(hello.body.readUInt32LE(0), 1);
  assert.equal(hello.body.readUInt32LE(4) & 1, 1, "read-only without --rw");
  const lookup = await call(request(LOOKUP, ROOT, Buffer.from("a")));
  assert.equal(lookup.error, 0);
  const id = attrId(lookup.body);
  assert.ok(id > 1n);
  const read = await call(request(READ, id, Buffer.concat([u64(0), u32(5), u32(0)])));
  assert.equal(read.error, 0);
  assert.equal(read.body.toString(), "hello");
  const listed = await call(request(READDIR, ROOT, Buffer.concat([u32(4096), u16(0), u16(0)])));
  assert.equal(listed.error, 0);
  assert.ok(listed.body.readUInt32LE(0) >= 2);
  const refused = await call(
    request(WRITE, id, Buffer.concat([u64(0), u32(1), u32(0), Buffer.from("x")])),
  );
  assert.equal(refused.error, 30);
});

test("kernel share --rw: CREATE, WRITE, GETATTR and UNLINK", async (t) => {
  const { l, call } = await shared(t, ["--rw"]);
  const hello = await call(request(HELLO, 0, Buffer.concat([u32(1), u32(0)])));
  assert.equal(hello.error, 0);
  assert.equal(hello.body.readUInt32LE(4) & 1, 0);
  const name = Buffer.from("made");
  const created = await call(
    request(
      CREATE,
      ROOT,
      Buffer.concat([u32(0o644), u32(1), u64(0), u64(0), u32(0), u16(name.length), u16(0), name]),
    ),
  );
  assert.equal(created.error, 0, `create error ${created.error}`);
  const id = attrId(created.body);
  const wrote = await call(
    request(WRITE, id, Buffer.concat([u64(0), u32(8), u32(0), Buffer.from("written\n")])),
  );
  assert.equal(wrote.error, 0);
  assert.equal(readFileSync(join(l.work, "made"), "utf8"), "written\n");
  const got = await call(request(GETATTR, id));
  assert.equal(got.error, 0);
  assert.equal(Number(got.body.readBigUInt64LE(8)), 8);
  const gone = await call(request(UNLINK, ROOT, Buffer.from("made")));
  assert.equal(gone.error, 0);
});

test("ctl share kernel returns the kernel socket", (t) => {
  const l = lab(t, { a: "hello\n" });
  l.ok("new", ".", "--name", "c", "--copy");
  const reply = JSON.parse(
    l.ok("ctl", "share", JSON.stringify({ checkout: "c", kernel: true, writable: true })),
  );
  l.cleanup.push(() => l.run("serve", "stop"));
  assert.equal(reply.ok.socket.endsWith("/shares/kernel/c.sock"), true);
});
