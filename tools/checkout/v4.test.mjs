// NFSv4.0: with a small client of this file that speaks COMPOUNDs, and with
// Linux's own where the tests may mount as root. Build first:
//   blood build -o checkout && node --test v4.test.mjs
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import {
  chmodSync,
  closeSync,
  mkdirSync,
  openSync,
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
  writeFileSync,
  writeSync,
} from "node:fs";
import { connect, createServer } from "node:net";
import { join } from "node:path";
import test from "node:test";
import { BIN, lab } from "./lab.mjs";

const u32 = (n) => {
  const b = Buffer.alloc(4);
  b.writeUInt32BE(n >>> 0);
  return b;
};
const u64 = (n) => {
  const b = Buffer.alloc(8);
  b.writeBigUInt64BE(BigInt(n));
  return b;
};
const opaque = (v) => {
  const b = Buffer.from(v);
  return Buffer.concat([u32(b.length), b, Buffer.alloc((4 - (b.length % 4)) % 4)]);
};
const all = (...parts) => Buffer.concat(parts.flat());

/** Reads a reply from the front. */
function reader(buf) {
  let at = 0;
  const r = {
    u32: () => ((at += 4), buf.readUInt32BE(at - 4)),
    u64: () => ((at += 8), buf.readBigUInt64BE(at - 8)),
    fixed: (n) => ((at += n), buf.subarray(at - n, at)),
    opaque: () => {
      const n = r.u32();
      const v = r.fixed(n);
      at += (4 - (n % 4)) % 4;
      return v;
    },
    rest: () => buf.subarray(at),
  };
  return r;
}

/** Calls `onRecord` with each whole record a socket gives. */
function records(socket, onRecord) {
  let held = Buffer.alloc(0);
  socket.on("data", (data) => {
    held = Buffer.concat([held, data]);
    while (held.length >= 4) {
      const n = held.readUInt32BE(0) & 0x7fffffff;
      if (held.length < 4 + n) break;
      onRecord(held.subarray(4, 4 + n));
      held = held.subarray(4 + n);
    }
  });
}
const marked = (body) => all(u32(0x80000000 + body.length), body);

async function dial(t, port) {
  const socket = connect(port, "127.0.0.1");
  t.after(() => socket.destroy());
  await new Promise((done, fail) => socket.once("connect", done).once("error", fail));
  const waiting = [];
  records(socket, (record) => waiting.shift()(record));
  let xid = 0;
  const rpc = (program, version, proc, args = Buffer.alloc(0)) => {
    const head = [++xid, 0, 2, program, version, proc, 0, 0, 0, 0].map(u32);
    socket.write(marked(all(head, args)));
    return new Promise((done) => waiting.push(done)).then((record) => {
      const r = reader(record);
      assert.equal(r.u32(), xid);
      r.u32();
      r.u32();
      r.u32();
      r.opaque();
      return r;
    });
  };
  /** Runs operations, each a number and its arguments. */
  const compound = async (ops, minor = 0) => {
    const r = await rpc(
      100003,
      4,
      1,
      all(
        opaque("t"),
        u32(minor),
        u32(ops.length),
        ops.map(([n, ...a]) => all(u32(n), ...a)),
      ),
    );
    assert.equal(r.u32(), 0, "the call was taken");
    const status = r.u32();
    r.opaque();
    return { status, done: r.u32(), r };
  };
  return { rpc, compound };
}

/** Runs a compound that must succeed, and gives what follows the last op's status. */
async function good(client, ops, results = []) {
  const got = await client.compound(ops);
  assert.equal(got.status, 0, `status of op ${ops[got.done - 1][0]}`);
  for (const [i, [n]] of ops.entries()) {
    assert.equal(got.r.u32(), n);
    assert.equal(got.r.u32(), 0);
    if (i < ops.length - 1) results[i]?.(got.r);
  }
  return got.r;
}

const PUTFH = (fh) => [22, opaque(fh)];
const LOOKUP = (name) => [15, opaque(name)];
const GETFH = [10];
const stateid = (r) => r.fixed(16);
const cinfo = (r) => r.fixed(20);
const bitmap = (r) => [...Array(r.u32())].map(() => r.u32());

/** A free port, so that a server that comes back can be asked for it again. */
const freePort = () =>
  new Promise((done) => {
    const s = createServer().listen(0, "127.0.0.1", () => {
      const { port } = s.address();
      s.close(() => done(port));
    });
  });

/** A lab whose server also listens where `ticket` says, for this machine. */
async function served(t, files = { a: "hello\n", "d/b": "two\n" }) {
  const l = lab(t, files);
  l.ok("new", ".", "--name", "c", "--copy");
  l.port = await freePort();
  l.listen = ["--listen", `127.0.0.1:${l.port}`, "--allow", "127.0.0.1"];
  l.ok("serve", "start", ...l.listen);
  l.ticket = () => l.ok("ticket", "c").match(/:\/c\/(\S+) FOLDER/)[1];
  return l;
}

/** The handle of the checkout, walked to as a mount walks. */
async function root(client, ticket) {
  const r = await good(client, [[24], LOOKUP("c"), LOOKUP(ticket), GETFH]);
  return r.opaque();
}

/** A client id, confirmed; `callback` is the port it can be called on. */
async function identify(client, name, callback = 0) {
  const address = callback ? `127.0.0.1.${callback >> 8}.${callback & 255}` : "";
  const args = all(u64(7), opaque(name), u32(0x40000000), opaque("tcp"), opaque(address), u32(1));
  const r = await good(client, [[35, args]]);
  const id = r.u64();
  const confirm = r.fixed(8);
  await good(client, [[36, u64(id), confirm]]);
  return id;
}

/** OPEN arguments: `access` 1 to read, 2 to write; `create` makes the file. */
const OPEN = (client, name, access, { create = false, deny = 0 } = {}) => [
  18,
  u32(0),
  u32(access),
  u32(deny),
  u64(client),
  opaque(`owner ${client}`),
  create ? all(u32(1), u32(0), u32(0), u32(0)) : u32(0),
  u32(0),
  opaque(name),
];

/** What an OPEN that worked gave. */
function opened(r) {
  const id = stateid(r);
  cinfo(r);
  r.u32();
  bitmap(r);
  const delegation = r.u32() === 1 ? stateid(r) : null;
  return { id, delegation };
}

const read = (id, at, count) => [25, id, u64(at), u32(count)];
const write = (id, at, text) => [38, id, u64(at), u32(2), opaque(text)];

test("NFSv4.0 compounds read, write and refuse as ovnfs does", async (t) => {
  const l = await served(t);
  const client = await dial(t, l.port);
  await client.rpc(100003, 4, 0);
  const other = await client.rpc(100003, 2, 0);
  assert.deepEqual([other.u32(), other.u32(), other.u32()], [2, 3, 4], "PROG_MISMATCH");
  assert.equal((await client.compound([[24]], 1)).status, 10021, "minor version 1");

  const ticket = l.ticket();
  const fh = await root(client, ticket);
  const second = await dial(t, l.port);
  const stolen = await second.compound([[24], LOOKUP("c"), LOOKUP(ticket)]);
  assert.equal(stolen.status, 2, "a ticket opens to one connection");
  assert.ok((await root(client, ticket)).equals(fh), "which may walk to it again");

  const refused = async (ops, status, why) =>
    assert.equal((await client.compound(ops)).status, status, why);
  await refused([[10]], 10020, "no file handle");
  await refused([[2]], 10044, "an operation there is not");
  await refused([PUTFH(fh), LOOKUP("..")], 10041, "a name that leaves its folder");
  await refused([PUTFH(fh), LOOKUP("n".repeat(256))], 63, "a name too long");
  await refused([PUTFH(fh), LOOKUP("none")], 2, "no entry");
  await refused([PUTFH(fh), [19, u32(0)]], 10004, "named attributes");
  await refused([PUTFH(fh), [11, opaque("x")]], 10020, "a link with nothing saved");
  await refused([[24], [28, opaque("c")]], 30, "the root is read only");
  await refused([PUTFH(Buffer.alloc(20, 1))], 70, "a handle of another server");

  const id = await identify(client, "one");
  await refused([PUTFH(fh), OPEN(id, "a", 1, { deny: 2 })], 10004, "share reservations");
  await refused([PUTFH(fh), OPEN(id + 1n, "a", 1)], 10022, "a client id never given");

  const r = await good(client, [PUTFH(fh), OPEN(id, "new", 3, { create: true })]);
  const file = opened(r);
  const made = await good(client, [PUTFH(fh), LOOKUP("new"), write(file.id, 0, "over v4\n")]);
  assert.equal(made.u32(), 8);
  assert.equal(readFileSync(join(l.work, "new"), "utf8"), "over v4\n");
  const back = await good(client, [PUTFH(fh), LOOKUP("new"), read(file.id, 5, 100)]);
  assert.equal(back.u32(), 1, "to the end");
  assert.equal(back.opaque().toString(), "v4\n");
  await good(client, [PUTFH(fh), LOOKUP("new"), [4, u32(0), file.id]]);
  await refused([PUTFH(fh), LOOKUP("new"), read(file.id, 0, 1)], 10025, "a closed stateid");
  const stale = Buffer.from(file.id);
  stale[4] ^= 1;
  await refused([PUTFH(fh), LOOKUP("new"), read(stale, 0, 1)], 10023, "another server's");

  // Folders, symbolic links, renaming and removing.
  const none = all(u32(0), u32(0));
  await good(client, [PUTFH(fh), [6, u32(2), opaque("dir"), none]]);
  await good(client, [PUTFH(fh), [6, u32(5), opaque("new"), opaque("ln"), none]]);
  await refused([PUTFH(fh), [6, u32(3), u32(1), u32(3), opaque("s"), none]], 10004, "devices");
  await good(client, [PUTFH(fh), [32], LOOKUP("dir"), [29, opaque("new"), opaque("moved")]]);
  assert.equal(readFileSync(join(l.work, "dir", "moved"), "utf8"), "over v4\n");
  await good(client, [PUTFH(fh), LOOKUP("dir"), [28, opaque("moved")]]);
  await good(client, [PUTFH(fh), [28, opaque("dir")]]);
  const list = await good(client, [PUTFH(fh), [26, u64(0), u64(0), u32(4096), u32(4096), u32(0)]]);
  list.u64();
  const names = [];
  while (list.u32() === 1) {
    list.u64();
    names.push(list.opaque().toString());
    bitmap(list);
    list.opaque();
  }
  assert.deepEqual(names, [".git", "a", "d", "ln"]);
});

test("NFSv4.0 locks keep two clients apart until they are given up", async (t) => {
  const l = await served(t);
  const one = await dial(t, l.port);
  const two = await dial(t, l.port);
  const fh = await root(one, l.ticket());
  const also = await root(two, l.ticket());
  assert.ok(fh.equals(also), "the mounts of a checkout share their handles");
  const a = await identify(one, "one");
  const b = await identify(two, "two");
  const open = async (client, id) => opened(await good(client, [PUTFH(fh), OPEN(id, "a", 3)])).id;
  const first = await open(one, a);
  const second = await open(two, b);
  const on = [PUTFH(fh), LOOKUP("a")];
  const lock = (openId, client, owner, at, length) => [
    12,
    u32(2),
    u32(0),
    u64(at),
    u64(length),
    u32(1),
    u32(0),
    openId,
    u32(0),
    u64(client),
    opaque(owner),
  ];
  const held = stateid(await good(one, [...on, lock(first, a, "mine", 0, 4)]));
  const denied = await two.compound([...on, lock(second, b, "theirs", 2, 4)]);
  assert.equal(denied.status, 10010);
  for (let i = 0; i < 2; i++) {
    denied.r.u32();
    denied.r.u32();
  }
  denied.r.u32();
  assert.equal(denied.r.u32(), 10010);
  assert.deepEqual([denied.r.u64(), denied.r.u64(), denied.r.u32()], [0n, 4n, 2]);
  assert.equal(denied.r.u64(), a);
  assert.equal(denied.r.opaque().toString(), "mine");
  const test2 = [13, u32(1), u64(0), u64(1), u64(b), opaque("theirs")];
  assert.equal((await two.compound([...on, test2])).status, 10010, "LOCKT sees it");
  await good(one, [...on, [14, u32(2), u32(0), held, u64(0), u64(4)]]);
  await good(two, [...on, test2]);
  await good(two, [...on, lock(second, b, "theirs", 0, 4)]);
  await good(two, [[39, u64(b), opaque("theirs")]]);
  await good(one, [...on, lock(first, a, "mine", 0, 4)]);
});

/** A client's callback: answers calls, and remembers which stateids were asked back. */
async function callbacks(t) {
  const asked = [];
  let called = () => {};
  const server = createServer((socket) => {
    records(socket, (record) => {
      const r = reader(record);
      const xid = r.u32();
      for (let i = 0; i < 4; i++) r.u32();
      const proc = r.u32();
      r.u32();
      r.opaque();
      r.u32();
      r.opaque();
      let results = Buffer.alloc(0);
      if (proc === 1) {
        r.opaque();
        r.u32();
        r.u32();
        r.u32();
        assert.equal(r.u32(), 4, "CB_RECALL");
        asked.push(Buffer.from(stateid(r)));
        results = all(u32(0), opaque(""), u32(1), u32(4), u32(0));
        called();
      }
      socket.write(marked(all([xid, 1, 0, 0, 0, 0].map(u32), results)));
    });
  });
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  t.after(() => server.close());
  return {
    port: server.address().port,
    asked,
    next: () => new Promise((done) => (called = done)),
  };
}

/** Runs the built program without stopping this one, which it may call. */
const run = (l, ...args) =>
  new Promise((done) =>
    spawn(BIN, args, { cwd: l.src, env: l.env, stdio: "ignore" }).on("exit", done),
  );

test("NFSv4.0 delegates a file read and asks it back when it changes", async (t) => {
  const l = await served(t);
  const cb = await callbacks(t);
  const one = await dial(t, l.port);
  const two = await dial(t, l.port);
  const fh = await root(one, l.ticket());
  await root(two, l.ticket());
  const a = await identify(one, "one", cb.port);
  const b = await identify(two, "two");

  const first = opened(await good(one, [PUTFH(fh), OPEN(a, "a", 1)]));
  assert.ok(first.delegation, "delegated to a client that can be called");
  const write2 = [PUTFH(fh), OPEN(b, "a", 2)];
  const recalled = cb.next();
  assert.equal((await two.compound(write2)).status, 10008, "DELAY while it is asked back");
  await recalled;
  assert.ok(cb.asked[0].equals(first.delegation));
  await good(one, [PUTFH(fh), LOOKUP("a"), [8, first.delegation]]);
  const writer = opened(await good(two, write2));
  await good(two, [PUTFH(fh), LOOKUP("a"), write(writer.id, 0, "new\n")]);
  const none = opened(await good(one, [PUTFH(fh), OPEN(a, "a", 1)]));
  assert.equal(none.delegation, null, "not while another writes it");
  await good(two, [PUTFH(fh), LOOKUP("a"), [4, u32(0), writer.id]]);

  // A change that does not come over NFSv4 is asked back for too.
  const again = opened(await good(one, [PUTFH(fh), OPEN(a, "a", 1)]));
  assert.ok(again.delegation);
  writeFileSync(join(l.work, "a"), "from outside\n");
  const outside = cb.next();
  await run(l, "status");
  await outside;
  assert.ok(cb.asked.at(-1).equals(again.delegation));
});

// Linux's own client, where the tests may mount as root.
const asRoot = process.platform === "linux" && spawnSync("sudo", ["-n", "true"]).status === 0;

test("Linux mounts NFSv4.0 and works in it like a folder", { skip: !asRoot }, async (t) => {
  const l = await served(t, { a: "hello\n", "d/b": "two\n" });
  const at = join(l.root, "m");
  mkdirSync(at);
  const sudo = (...args) => {
    const r = spawnSync("sudo", args, { encoding: "utf8", timeout: 30000 });
    assert.equal(r.status, 0, `${args.join(" ")}: ${r.stderr}`);
  };
  const line = l
    .ok("ticket", "c")
    .match(/NFSv4:\s+mount (.*) FOLDER/)[1]
    .split(" ");
  sudo("/bin/mount", ...line, at);
  l.cleanup.push(() => spawnSync("sudo", ["/bin/umount", "-f", "-l", at]));
  const mounted = () => readFileSync("/proc/self/mounts", "utf8");
  assert.match(mounted(), new RegExp(` ${at} nfs4 `));
  assert.match(mounted(), /vers=4\.0/);
  const under = (p) => readFileSync(join(l.work, p), "utf8");
  const read = (p) => readFileSync(join(at, p), "utf8");

  assert.deepEqual(readdirSync(at).sort(), [".git", "a", "d"]);
  assert.equal(read("d/b"), "two\n");
  writeFileSync(join(at, "new"), "made\n");
  assert.equal(under("new"), "made\n");
  mkdirSync(join(at, "n/m"), { recursive: true });
  renameSync(join(at, "new"), join(at, "n/m/moved"));
  assert.equal(under("n/m/moved"), "made\n");
  const long = "l".repeat(255);
  writeFileSync(join(at, long), "long\n");
  assert.equal(under(long), "long\n");
  const big = randomBytes(5 << 20);
  writeFileSync(join(at, "big"), big);
  assert.ok(readFileSync(join(l.work, "big")).equals(big));
  assert.ok(readFileSync(join(at, "big")).equals(big));
  truncateSync(join(at, "big"), 3);
  assert.equal(statSync(join(l.work, "big")).size, 3);
  symlinkSync("a", join(at, "ln"));
  assert.equal(readlinkSync(join(at, "ln")), "a");
  chmodSync(join(at, "a"), 0o444);
  assert.equal(statSync(join(l.work, "a")).mode & 0o777, 0o444);
  chmodSync(join(at, "a"), 0o644);
  // Made read-only while open, and still written through what was open.
  const own = openSync(join(at, "object"), "w", 0o444);
  writeSync(own, "object\n");
  closeSync(own);
  assert.equal(under("object"), "object\n");
  const many = Array.from({ length: 1500 }, (_, i) => `f${i}`);
  mkdirSync(join(at, "many"));
  for (const name of many) writeFileSync(join(at, "many", name), "");
  assert.equal(readdirSync(join(at, "many")).length, 1500);
  for (const name of many) rmSync(join(at, "many", name));
  rmdirSync(join(at, "many"));
  rmSync(join(at, "n"), { recursive: true });
  assert.deepEqual(readdirSync(join(l.work, "d")), ["b"]);
  assert.ok(!readdirSync(l.work).includes("n"));
  // POSIX locks go to the server: without them the client says ENOLCK.
  sudo(
    "python3",
    "-c",
    `import fcntl; f = open("${join(at, "a")}", "r+"); fcntl.lockf(f, fcntl.LOCK_EX); fcntl.lockf(f, fcntl.LOCK_UN)`,
  );

  // A change made beside the mount is read at once: a delegation is asked back.
  assert.equal(read("a"), "hello\n");
  writeFileSync(join(l.work, "a"), "beside\n");
  await run(l, "status");
  assert.equal(read("a"), "beside\n");
  // It was: the kernel was given one and has handed it back.
  const stats = readFileSync("/proc/self/mountstats", "utf8").split(` mounted on ${at} `)[1];
  assert.match(stats, /DELEGRETURN: [1-9]/);

  // A file open across a restart of the server.
  const held = openSync(join(at, "open"), "w+");
  writeSync(held, "before ");
  l.ok("serve", "restart", ...l.listen);
  writeSync(held, "after\n");
  const got = Buffer.alloc(13);
  assert.equal(readSync(held, got, 0, 13, 0), 13);
  assert.equal(got.toString(), "before after\n");
  closeSync(held);
  assert.equal(under("open"), "before after\n");
  sudo("/bin/umount", at);
  assert.ok(!mounted().includes(` ${at} nfs4 `));
});

test("one NFSv4 mount of @all holds every checkout", { skip: !asRoot }, async (t) => {
  const l = lab(t, { a: "one\n" });
  // Only root may mount by NFS here: `mount` and `umount` that ask for it.
  const bin = join(l.root, "bin");
  mkdirSync(bin);
  for (const name of ["mount", "umount"]) {
    writeFileSync(join(bin, name), `#!/bin/sh\nexec sudo -n /usr/bin/${name} "$@"\n`);
    chmodSync(join(bin, name), 0o755);
  }
  l.env.PATH = `${bin}:${process.env.PATH}`;
  l.ok("new", ".", "--name", "first");
  l.ok("new", ".", "--name", "second");
  const at = join(l.root, "all");
  const mounted = () => readFileSync("/proc/self/mounts", "utf8");
  const until = async (ok, what) => {
    for (let k = 0; k < 200; k++) {
      if (ok()) return;
      await new Promise((done) => setTimeout(done, 50));
    }
    assert.fail(what);
  };
  l.ok("mount", "@all", at);
  t.after(() => spawnSync("sudo", ["-n", "/usr/bin/umount", "-f", "-l", at]));
  assert.match(mounted(), new RegExp(` ${at} nfs4 `));
  assert.deepEqual(readdirSync(at).sort(), ["first", "second"]);
  assert.equal(readFileSync(join(at, "first", "a"), "utf8"), "one\n");
  writeFileSync(join(at, "second", "a"), "two\n");
  assert.equal(l.ok("diff", "second"), "M\ta");
  assert.equal(l.ok("diff", "first"), "");
  // A checkout made later is there too.
  l.ok("new", ".", "--name", "third");
  await until(() => readdirSync(at).includes("third"), "the new checkout is listed");
  assert.equal(readFileSync(join(at, "third", "a"), "utf8"), "one\n");
  l.ok("serve", "restart");
  assert.equal(readFileSync(join(at, "first", "a"), "utf8"), "one\n");
  l.ok("unmount", at);
  assert.ok(!mounted().includes(` ${at} nfs4 `));
  assert.match(l.run("mount", "@all", at, "--proto", "fuse").stderr, /one NFSv4 mount/);
});
