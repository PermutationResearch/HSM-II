// ovnfs's admin socket: frames of a length and JSON, one connection for many
// requests.

import assert from "node:assert/strict";
import { chmodSync, mkdirSync, writeFileSync } from "node:fs";
import { connect } from "node:net";
import { join } from "node:path";
import { test } from "node:test";

import { lab } from "./lab.mjs";

/** A caller of the socket: `send` an object, `next` frame that comes. */
async function caller(t, path) {
  const socket = connect(path);
  t.after(() => socket.destroy());
  await new Promise((done, failed) => socket.once("connect", done).once("error", failed));
  let held = Buffer.alloc(0);
  const frames = [];
  const waiting = [];
  socket.on("data", (d) => {
    held = Buffer.concat([held, d]);
    while (held.length >= 4 && held.length >= 4 + held.readUInt32LE(0)) {
      const end = 4 + held.readUInt32LE(0);
      const frame = JSON.parse(held.subarray(4, end));
      held = held.subarray(end);
      if (waiting.length) waiting.shift()(frame);
      else frames.push(frame);
    }
  });
  const send = (value) => {
    const body = Buffer.from(JSON.stringify(value));
    const head = Buffer.alloc(4);
    head.writeUInt32LE(body.length);
    socket.write(Buffer.concat([head, body]));
  };
  const next = () =>
    frames.length ? Promise.resolve(frames.shift()) : new Promise((done) => waiting.push(done));
  const ask = async (value) => (send(value), next());
  return { socket, send, next, ask };
}

async function served(t) {
  const l = lab(t, { a: "one\n" });
  // A `git` that takes its time over a search, to have something to cancel.
  const bin = join(l.root, "bin");
  mkdirSync(bin);
  writeFileSync(
    join(bin, "git"),
    `#!/bin/sh\ncase " $* " in *" grep "*) sleep 30;; esac\nPATH=\${PATH#*:} exec git "$@"\n`,
  );
  chmodSync(join(bin, "git"), 0o755);
  l.env.PATH = `${bin}:${process.env.PATH}`;
  l.ok("serve", "start");
  l.socket = JSON.parse(l.ok("--json", "serve", "status")).socket;
  for (let k = 0; k < 100; k++) {
    try {
      const c = await caller(t, l.socket);
      return [l, c];
    } catch {
      await new Promise((done) => setTimeout(done, 50));
    }
  }
  assert.fail(`nothing answers ${l.socket}`);
}

test("the admin socket says hello and answers requests by their ids", async (t) => {
  const [l, c] = await served(t);
  const { welcome } = await c.ask({ hello: { client: "test" } });
  assert.equal(welcome.version, 5);
  assert.ok(welcome.ops.includes("subscribe") && !welcome.ops.includes("profile"));
  assert.equal(welcome.mount, l.env.CHECKOUTS_DIR);
  assert.equal(welcome.state, l.env.CHECKOUTS_STATE);

  const made = await c.ask({ id: 7, new: { dir: l.src, name: "c" } });
  assert.equal(made.id, 7, JSON.stringify(made));
  assert.ok(made.ok, JSON.stringify(made));
  const listed = await c.ask({ id: 8, ls: {} });
  assert.match(JSON.stringify(listed.ok), /"c"/);

  const shared = await c.ask({ id: 12, share: { checkout: "c", writable: true } });
  assert.equal(shared.id, 12);
  assert.equal(shared.ok.socket, join(l.env.CHECKOUTS_STATE, "shares", "c.sock"));

  assert.equal((await c.ask({ id: 9, profile: {} })).error.code, "unsupported");
  assert.equal((await c.ask({ id: 10, diff: [] })).error.code, "invalid");
  assert.equal((await c.ask({ id: 11, diff: { checkout: "none" } })).error.code, "io");
  assert.deepEqual((await c.ask({ ls: {} })).id, 0);
});

test("subscribe tells what happens, once a connection", async (t) => {
  const [l, c] = await served(t);
  await c.ask({ hello: {} });
  assert.deepEqual(await c.ask({ id: 1, subscribe: {} }), { id: 1, ok: {} });
  assert.equal((await c.ask({ id: 2, subscribe: {} })).error.code, "invalid");
  l.ok("new", ".", "--name", "c");
  const { event } = await c.next();
  const [name, about] = Object.entries(event)[0];
  assert.ok(name.length > 0);
  assert.equal(about.checkout, "c");
});

test("a request can be cancelled, and others are answered meanwhile", async (t) => {
  const [l, c] = await served(t);
  await c.ask({ hello: {} });
  l.ok("new", ".", "--name", "c");
  c.send({ id: 1, grep: { checkout: "c", pattern: "one" } });
  assert.equal((await c.ask({ id: 2, ls: {} })).id, 2);
  c.send({ id: 1, ls: {} });
  assert.equal((await c.next()).error.message, "request id already active");
  const began = Date.now();
  assert.equal((await c.ask({ cancel: 1 })).error.code, "canceled");
  assert.ok(Date.now() - began < 5000);
});

test("a frame that is no hello, or too long, ends the connection", async (t) => {
  const [l, c] = await served(t);
  assert.equal((await c.ask({ id: 1, ls: {} })).error.code, "invalid");
  await new Promise((done) => c.socket.once("close", done));
  const other = await caller(t, l.socket);
  other.socket.write(Buffer.from([255, 255, 255, 127]));
  assert.equal((await other.next()).error.code, "invalid");
});
