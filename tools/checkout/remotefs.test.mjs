// `share CHECKOUT`: the remote-fs protocol, spoken to the program as its client
// speaks it. The frames follow ovnfs's public source; the virtual machine that
// uses them has not been tried.

import assert from "node:assert/strict";
import { existsSync, readFileSync, symlinkSync } from "node:fs";
import { connect } from "node:net";
import { join } from "node:path";
import { test } from "node:test";
import { lab, slam } from "./lab.mjs";

/** One connection: `call` sends a request and gives back its reply. */
function client(t, path) {
  const socket = connect(path);
  t.after(() => socket.destroy());
  let got = Buffer.alloc(0);
  let wake = () => {};
  socket.on("data", (more) => {
    got = Buffer.concat([got, more]);
    wake();
  });
  let id = 0;
  return async (request, data) => {
    const json = Buffer.from(JSON.stringify({ tag: "home", ...request }));
    const n = Buffer.alloc(4);
    n.writeUInt32LE(json.length);
    const body = data === undefined ? json : Buffer.concat([n, json, Buffer.from(data)]);
    const head = Buffer.alloc(9);
    head.writeUInt32LE(body.length, 0);
    head.writeUInt8(data === undefined ? 1 : 5, 4);
    head.writeUInt32LE(++id, 5);
    socket.write(Buffer.concat([head, body]));
    while (got.length < 9 || got.length < 9 + got.readUInt32LE(0)) {
      await new Promise((done) => (wake = done));
    }
    const length = got.readUInt32LE(0);
    const type = got.readUInt8(4);
    assert.equal(got.readUInt32LE(5), id);
    const reply = Buffer.from(got.subarray(9, 9 + length));
    got = got.subarray(9 + length);
    if (type === 3) return reply.toString();
    const value = JSON.parse(reply.toString());
    return type === 4 ? { error: value.code } : value;
  };
}

/** A copied checkout `c` of the usual test project, shared with `flags`. */
async function shared(t, flags) {
  const l = lab(t, { a: "hello\n", "d/b": "inside\n" });
  symlinkSync("d", join(l.src, "ln"));
  l.git("add", "-A");
  l.git("commit", "-qm", "a link");
  l.ok("new", ".", "--name", "c", "--copy");
  const path = l.ok("share", "c", ...flags);
  l.cleanup.push(() => l.run("serve", "stop"));
  return { l, path, call: client(t, path) };
}

test("share: reads and writes a checkout over remote-fs", async (t) => {
  const { l, path, call } = await shared(t, ["--rw"]);
  assert.ok(path.endsWith("/shares/c.sock"), path);
  assert.equal((await call({ op: "stat", path: "a" })).size, 6);
  const names = (await call({ op: "list", path: "" })).entries.map((e) => e.name);
  assert.ok(names.includes("a") && names.includes("d"), names.join());
  assert.equal(await call({ op: "read", path: "a", offset: 1, len: 3 }), "ell");
  const made = await call({ op: "create", path: "d/new", mode: 0o600, uid: 0, gid: 0 });
  assert.deepEqual([made.kind, made.size, made.mode], ["file", 0, 0o600]);
  assert.deepEqual(await call({ op: "write", path: "d/new", offset: 0 }, "written\n"), {
    written: 8,
  });
  assert.equal(readFileSync(join(l.work, "d/new"), "utf8"), "written\n");
  assert.deepEqual(await call({ op: "sync", path: "d/new", release: true }), {});
  assert.equal((await call({ op: "setattr", path: "d/new", size: 2 })).size, 2);
  await call({ op: "mkdir", path: "e", mode: 0o755, uid: 0, gid: 0 });
  await call({ op: "rename", from: "d/new", to: "e/moved", noreplace: true });
  assert.equal(readFileSync(join(l.work, "e/moved"), "utf8"), "wr");
  assert.deepEqual(await call({ op: "rename", from: "a", to: "e/moved", noreplace: true }), {
    error: "exists",
  });
  assert.deepEqual(await call({ op: "rmdir", path: "e" }), { error: "not_empty" });
  await call({ op: "unlink", path: "e/moved" });
  await call({ op: "rmdir", path: "e" });
  assert.ok(!existsSync(join(l.work, "e")));
  assert.deepEqual(await call({ op: "stat", path: "gone" }), { error: "not_found" });
  assert.deepEqual(await call({ op: "stat", path: "../x" }), { error: "bad_request" });
  assert.deepEqual(await call({ op: "hello" }), { error: "unsupported" });
});

test("share: without --rw nothing changes, and links do not lead out", async (t) => {
  const { l, call } = await shared(t, []);
  assert.equal(await call({ op: "read", path: "ln/b", offset: 0, len: 100 }), "inside\n");
  for (const op of ["unlink", "write"]) {
    assert.deepEqual(await call({ op, path: "a", offset: 0 }, op === "write" ? "x" : undefined), {
      error: "rofs",
    });
  }
  assert.equal(readFileSync(join(l.work, "a"), "utf8"), "hello\n");
});

test("share --json and ctl share return usable sockets for both access modes", async (t) => {
  const l = lab(t, { "hello.txt": "from the host\n" });
  l.ok("new", ".", "--name", "c", "--copy");
  l.cleanup.push(() => l.run("serve", "stop"));
  const expected = join(l.env.CHECKOUTS_STATE, "shares", "c.sock");
  for (const writable of [false, true]) {
    const flags = writable ? ["--rw"] : [];
    const { socket } = JSON.parse(l.ok("share", "c", ...flags, "--json"));
    assert.equal(socket, expected);
    assert.equal(l.ok("share", "c", ...flags), socket);
    const args = JSON.stringify({ checkout: "c", writable });
    const reply = JSON.parse(l.ok("ctl", "share", args));
    assert.equal(reply.id, 1);
    assert.equal(reply.ok.socket, socket);
    const call = client(t, reply.ok.socket);
    assert.equal(
      await call({ op: "read", path: "hello.txt", offset: 0, len: 64 }),
      "from the host\n",
    );
    const result = await call({ op: "write", path: "hello.txt", offset: 0 }, "guest");
    assert.deepEqual(result, writable ? { written: 5 } : { error: "rofs" });
  }
  assert.match(l.ok("diff", "c"), /M\thello\.txt/);
  assert.equal(l.has("hello.txt"), "from the host\n");
});

test("a client that leaves at once does not end a share", async (t) => {
  const { path, call } = await shared(t, []);
  await slam({ path });
  assert.equal((await call({ op: "stat", path: "a" })).size, 6);
  assert.equal((await client(t, path)({ op: "stat", path: "a" })).size, 6);
});

test("share runs in the background, is one for each way, and ends with the checkout", async (t) => {
  const { l, path, call } = await shared(t, []);
  assert.equal(l.ok("share", "c"), path);
  assert.equal((await call({ op: "stat", path: "a" })).size, 6);
  // Asked to let it write, the socket is made anew.
  assert.equal(l.ok("share", "c", "--rw"), path);
  const writing = client(t, path);
  const made = await writing({ op: "create", path: "new", mode: 0o644, uid: 0, gid: 0 });
  assert.equal(made.kind, "file");
  const gone = async () => {
    for (let n = 0; n < 60 && existsSync(path); n++) await new Promise((r) => setTimeout(r, 100));
    return !existsSync(path);
  };
  l.ok("serve", "stop");
  assert.ok(await gone(), "serve stop left the share");
  assert.equal(l.ok("share", "c"), path);
  l.ok("rm", "--force", "c");
  assert.ok(await gone(), "the share outlived its checkout");
});
