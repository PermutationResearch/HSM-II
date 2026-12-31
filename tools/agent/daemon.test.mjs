// Drive the real session clients over pipes in an empty project. No model call.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createInterface } from "node:readline";
import test from "node:test";

const program = resolve(process.env.AGENT_BIN ?? join(import.meta.dirname, "agent"));
const empty = { sessions: [], units: [] };

// Construct a local DB with a rejecting second insert. A daemon that deletes
// or inserts outside the transaction loses the previous committed snapshot.
function database(f, script) {
  const file = join(f.state, "daemon", "registry-all.sqlite");
  const result = spawnSync(
    "python3",
    [
      "-I",
      "-c",
      "import sqlite3,sys; db=sqlite3.connect(sys.argv[1]); db.executescript(sys.stdin.read()); db.close()",
      file,
    ],
    { input: script, encoding: "utf8", cwd: f.root },
  );
  assert.equal(result.status, 0, result.error?.message ?? result.stderr);
}

function addUnit(f) {
  const owner = "chat-fixture";
  const base = join(f.state, owner, "jobs", "fixture");
  mkdirSync(join(f.state, owner, "jobs"), { recursive: true });
  mkdirSync(join(f.state, "services"), { recursive: true });
  writeFileSync(
    join(f.state, "services", "abcd1234.json"),
    JSON.stringify({
      id: "abcd1234",
      name: "fixture",
      base,
      root: f.src,
    }),
  );
  writeFileSync(base + ".json", '{"command":"private"}');
  writeFileSync(base + ".log", "private");
  writeFileSync(base + ".mode", "persist");
  writeFileSync(base + ".state", JSON.stringify({ keeper: process.pid, again: 3 }));
  return { base, owner };
}

function fixture(t) {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "agent-owner-")));
  const state = join(root, "state");
  const src = join(root, "src");
  mkdirSync(src);
  mkdirSync(state);
  const env = {
    HOME: root,
    PATH: process.env.PATH,
    TMPDIR: root,
    AGENT_CONFIG: join(root, "config"),
    AGENT_STATE: state,
    AGENT_PROJECT_MODE: "isolated",
    AGENT_API_KEY: "fixture",
  };
  const chat = [
    "chat",
    src,
    "--network",
    "none",
    "--model",
    "fixture",
    "--url",
    "http://127.0.0.1:1/v1",
  ];
  const children = new Set();
  t.after(async () => {
    for (const child of children) child.kill("SIGKILL");
    await Promise.all([...children].map((child) => child.closed));
    rmSync(root, { recursive: true, force: true, maxRetries: 5 });
  });
  const run = (...args) =>
    spawnSync(program, args, {
      cwd: src,
      env,
      encoding: "utf8",
      input: "",
      timeout: 8000,
    });
  const sessions = (...args) => {
    const result = run("sessions", ...args);
    assert.equal(result.status, 0, result.error?.message ?? result.stderr);
    return JSON.parse(result.stdout);
  };
  function start(...args) {
    const child = spawn(program, args, { cwd: src, env });
    children.add(child);
    child.closed = once(child, "close").finally(() => children.delete(child));
    const rows = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
    let err = "";
    child.stderr.setEncoding("utf8").on("data", (s) => {
      err += s;
    });
    const read = async (wanted = () => true) => {
      const deadline = setTimeout(() => child.kill("SIGKILL"), 8000);
      try {
        for (;;) {
          const line = await rows.next();
          assert.ok(!line.done, err || "stream ended before expected event");
          const v = JSON.parse(line.value);
          if (wanted(v)) return v;
        }
      } finally {
        clearTimeout(deadline);
      }
    };
    return {
      child,
      read,
      send: (data) => child.stdin.write(JSON.stringify(data) + "\n"),
      async end() {
        child.stdin.end();
        assert.equal((await child.closed)[0], 0, err);
      },
    };
  }
  return { root, state, src, chat, start, sessions, run };
}

test(
  "one daemon and one session writer, with live project snapshots and normal release",
  { timeout: 30000 },
  async (t) => {
    const f = fixture(t);
    const watch = f.start("sessions", "daemon", f.src);
    assert.deepEqual(await watch.read(), empty);
    const second = f.run("sessions", "daemon");
    assert.notEqual(second.status, 0);
    assert.match(second.stderr, /already running/i);
    const a = f.start(...f.chat, "--json");
    const name = (await a.read((v) => v.type === "chat")).text;
    assert.match(name, /^chat-/);
    const board = { sessions: [{ session: name, pid: a.child.pid }], units: [] };
    assert.deepEqual(await watch.read(), board);
    assert.deepEqual(f.sessions("owners"), board);
    assert.deepEqual(f.sessions("owners", f.root), empty);
    assert.deepEqual(f.sessions("lease-json", name), { held: [name], unknown: [] });
    const before = readFileSync(join(f.state, name, "chat.json"));
    const conflict = f.run(...f.chat, "--json", "--resume", name);
    assert.notEqual(conflict.status, 0);
    assert.match(conflict.stderr, /already open/i);
    assert.deepEqual(readFileSync(join(f.state, name, "chat.json")), before);
    assert.deepEqual(f.sessions("owners"), board);
    await a.end();
    assert.deepEqual(await watch.read(), empty);
    assert.equal(existsSync(join(f.state, name, "open")), false);
    assert.deepEqual(f.sessions("lease-json", name), { held: [], unknown: [] });
  },
);

test(
  "a crash releases ownership, while a live legacy owner remains protected",
  { timeout: 25000 },
  async (t) => {
    const f = fixture(t);
    const a = f.start(...f.chat, "--json");
    const name = (await a.read((v) => v.type === "chat")).text;
    a.child.kill("SIGKILL");
    await a.child.closed;
    const watch = f.start("sessions", "daemon");
    assert.deepEqual(await watch.read(), empty);
    assert.equal(existsSync(join(f.state, "daemon", name)), false);
    const b = f.start(...f.chat, "--json", "--resume", name);
    assert.equal((await b.read((v) => v.type === "chat")).text, name);
    assert.equal((await watch.read()).sessions[0].pid, b.child.pid);
    await b.end();
    writeFileSync(join(f.state, name, "open"), String(process.pid));
    const blocked = f.run(...f.chat, "--json", "--resume", name);
    assert.notEqual(blocked.status, 0);
    assert.match(blocked.stderr, /already open/i);
    assert.equal(readFileSync(join(f.state, name, "open"), "utf8"), String(process.pid));
  },
);

test(
  "RPC and ACP report the same lease and leave no owners after exit",
  { timeout: 30000 },
  async (t) => {
    const f = fixture(t);
    const rpc = f.start(...f.chat, "--mode", "rpc", "--no-ui");
    await rpc.read((v) => v.type === "ready");
    rpc.send({ id: "state", type: "get_state" });
    const session = (await rpc.read((v) => v.id === "state")).data.sessionId;
    rpc.send({ id: "lease", type: "get_session_lease", sessionIds: [session] });
    assert.deepEqual((await rpc.read((v) => v.id === "lease")).data.held, [session]);
    const name = f.sessions("owners").sessions[0].session;
    await rpc.end();
    assert.deepEqual(f.sessions("owners"), empty);
    const editor = f.start(...f.chat, "--acp");
    const load = (id) =>
      editor.send({
        id,
        jsonrpc: "2.0",
        method: "session/load",
        params: { cwd: f.src, sessionId: name },
      });
    load(1);
    assert.equal((await editor.read((v) => v.id === 1)).result.sessionId, name);
    load(2);
    assert.match((await editor.read((v) => v.id === 2)).error.message, /already open/i);
    assert.equal(f.sessions("owners").sessions[0].pid, editor.child.pid);
    await editor.end();
    assert.deepEqual(f.sessions("owners"), empty);
  },
);

test("discovery refuses a linked registry", (t) => {
  const f = fixture(t);
  symlinkSync(f.src, join(f.state, "daemon"));
  const blocked = f.run("sessions", "owners");
  assert.notEqual(blocked.status, 0);
  assert.match(blocked.stderr, /private directory/i);
  assert.equal(existsSync(join(f.src, "daemon.lock")), false);
});

test(
  "restored keeper state exposes lifecycle changes without shell commands or output",
  { timeout: 20000 },
  async (t) => {
    const f = fixture(t);
    const { base, owner } = addUnit(f);
    const watch = f.start("sessions", "daemon", f.src);
    const unit = {
      id: "abcd1234",
      owner,
      mode: "persist",
      restarts: 3,
      status: "running",
      exit: null,
    };
    assert.deepEqual(await watch.read(), { sessions: [], units: [unit] });
    writeFileSync(base + ".exit", "7");
    assert.deepEqual(await watch.read(), {
      sessions: [],
      units: [{ ...unit, status: "ended", exit: 7 }],
    });
    assert.deepEqual(f.sessions("owners", f.root), empty);
  },
);

test(
  "published batches survive a daemon crash and snapshots remain project scoped",
  { timeout: 30000 },
  async (t) => {
    const f = fixture(t);
    const miss = f.run("sessions", "snapshot", f.src);
    assert.notEqual(miss.status, 0);
    assert.equal(miss.stdout, "");
    const first = f.start(...f.chat, "--json");
    const name = (await first.read((v) => v.type === "chat")).text;
    const { base, owner } = addUnit(f);
    const watch = f.start("sessions", "daemon", f.src);
    const board = {
      sessions: [{ session: name, pid: first.child.pid }],
      units: [
        { id: "abcd1234", owner, mode: "persist", restarts: 3, status: "running", exit: null },
      ],
    };
    assert.deepEqual(await watch.read(), board);
    const busy = f.run("sessions", "snapshot", f.src);
    assert.notEqual(busy.status, 0);
    assert.equal(busy.stdout, "");
    // No graceful shutdown or subsequent poll can rescue an early publication.
    watch.child.kill("SIGKILL");
    await watch.child.closed;
    await first.end();
    writeFileSync(base + ".exit", "0");
    assert.deepEqual(f.sessions("snapshot", f.src), board);
    assert.notEqual(f.run("sessions", "snapshot").status, 0);
    assert.notEqual(f.run("sessions", "snapshot", f.root).status, 0);
    const live = f.sessions("owners", f.src);
    assert.deepEqual(live.sessions, []);
    assert.equal(live.units[0].status, "ended");
    const next = f.start("sessions", "daemon", f.src);
    assert.deepEqual(await next.read(), live);
    next.child.kill("SIGTERM");
    await next.child.closed;
    assert.deepEqual(f.sessions("snapshot", f.src), live);
  },
);

test(
  "failed session and unit batch publishes nothing and retains the previous board",
  { timeout: 20000 },
  async (t) => {
    const f = fixture(t);
    const writer = f.start(...f.chat, "--json");
    await writer.read((v) => v.type === "chat");
    addUnit(f);
    const previous = { session: "chat-earlier", pid: 1234 };
    database(
      f,
      `
    CREATE TABLE board (
      kind TEXT NOT NULL CHECK(kind != 'unit'), payload TEXT NOT NULL, PRIMARY KEY(kind,payload)
    );
    INSERT INTO board VALUES ('session', '${JSON.stringify(previous)}');
  `,
    );
    const before = { sessions: [previous], units: [] };
    assert.deepEqual(f.sessions("snapshot"), before);
    const failed = f.run("sessions", "daemon");
    assert.notEqual(failed.status, 0);
    assert.equal(failed.stdout, "");
    assert.match(failed.stderr, /commit|publish/i);
    assert.deepEqual(f.sessions("snapshot"), before);
    await writer.end();
  },
);

test("a linked database is refused before a database connection is opened", (t) => {
  const f = fixture(t);
  assert.deepEqual(f.sessions("owners"), empty);
  const target = join(f.root, "private");
  symlinkSync(target, join(f.state, "daemon", "registry-all.sqlite"));
  for (const mode of ["snapshot", "daemon"]) {
    const result = f.run("sessions", mode);
    assert.notEqual(result.status, 0);
    assert.equal(result.stdout, "");
    assert.equal(existsSync(target), false);
  }
});

test("a malformed durable row cannot leak raw payload or publish a partial board", (t) => {
  const f = fixture(t);
  assert.deepEqual(f.sessions("owners"), empty);
  database(
    f,
    `
    CREATE TABLE board (kind TEXT NOT NULL, payload TEXT NOT NULL, PRIMARY KEY(kind,payload));
    INSERT INTO board VALUES ('session', '{"session":"chat-earlier","pid":1234}');
    INSERT INTO board VALUES ('unit', 'private bad payload');
  `,
  );
  const invalid = f.run("sessions", "snapshot");
  assert.notEqual(invalid.status, 0);
  assert.equal(invalid.stdout, "");
  assert.doesNotMatch(invalid.stderr, /private bad payload/);
  assert.deepEqual(f.sessions("owners"), empty);
});

test(
  "one committed registry publication recovers all concurrent session owners",
  { timeout: 30000 },
  async (t) => {
    const f = fixture(t);
    const clients = Array.from({ length: 6 }, () => f.start(...f.chat, "--json"));
    const names = await Promise.all(
      clients.map(async (c) => (await c.read((v) => v.type === "chat")).text),
    );
    const owners = f.sessions("owners");
    assert.deepEqual(owners.sessions.map((s) => s.session).sort(), names.slice().sort());
    const watcher = f.start("sessions", "daemon");
    assert.deepEqual(await watcher.read(), owners);
    watcher.child.kill("SIGKILL");
    await watcher.child.closed;
    await Promise.all(clients.map((c) => c.end()));
    assert.deepEqual(f.sessions("owners"), empty);
    assert.deepEqual(f.sessions("snapshot"), owners);
  },
);
