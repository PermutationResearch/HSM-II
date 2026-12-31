// Runs the built program against a stand-in for E2B, which can fail on demand.
//   blood build -o e2b && node --test cli.test.mjs
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import test from "node:test";

const BIN = process.env.E2B_BIN ?? resolve(import.meta.dirname, "e2b");
const KEY = 'test-key-"quoted\\';

const frame = (value, flag = 0) => {
  const body = Buffer.from(JSON.stringify(value));
  const head = Buffer.alloc(5);
  head[0] = flag;
  head.writeUInt32BE(body.length, 1);
  return Buffer.concat([head, body]);
};
const said = (stream, text) =>
  frame({ event: { data: { [stream]: Buffer.from(text).toString("base64") } } });
const ended = (exitCode) =>
  Buffer.concat([
    frame({ event: { end: { exitCode, exited: true, status: "exit" } } }),
    frame({}, 2),
  ]);

/** `on` may answer a request itself: { create, start, file, destroy }. */
async function lab(t, on = {}) {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "e2b-test-")));
  const src = join(root, "src");
  const temp = join(root, "tmp");
  mkdirSync(src);
  mkdirSync(temp);
  const l = {
    root,
    src,
    temp,
    alive: new Map(),
    orders: [],
    uploads: [],
    commands: [],
    made: 0,
    list: "",
  };
  const server = createServer((req, res) => {
    const parts = [];
    req.on("data", (d) => parts.push(d));
    req.on("end", () => {
      const body = Buffer.concat(parts);
      const url = new URL(req.url, "http://x");
      const send = (status, value) => {
        res.writeHead(status);
        res.end(
          typeof value === "string" || Buffer.isBuffer(value) ? value : JSON.stringify(value),
        );
      };
      const box = req.headers["e2b-sandbox-id"];
      if (!box && req.headers["x-api-key"] !== KEY) return send(401, { message: "bad key" });
      if (box && req.headers["x-access-token"] !== `token-${box}`)
        return send(401, { message: "bad token" });
      if (req.method === "POST" && url.pathname === "/v2/sandboxes") {
        const once = req.headers["idempotency-key"];
        l.orders.push({ once, ...JSON.parse(body) });
        const id = `box${l.made}`;
        const make = () => {
          l.made++;
          l.alive.set(id, true);
          send(201, { sandboxID: id, envdAccessToken: `token-${id}`, cpuCount: 2, memoryMB: 512 });
        };
        return on.create ? on.create({ send, make, n: l.orders.length }) : make();
      }
      if (req.method === "GET" && url.pathname === "/v2/sandboxes") {
        l.list = url.searchParams.get("metadata");
        return send(
          200,
          [...l.alive.keys()].map((sandboxID) => ({
            sandboxID,
            templateID: "base",
            state: "running",
            startedAt: "now",
          })),
        );
      }
      if (req.method === "DELETE") {
        const id = url.pathname.split("/").pop();
        if (on.destroy) return on.destroy({ send, id });
        return l.alive.delete(id) ? send(204, "") : send(404, {});
      }
      if (url.pathname.endsWith("/snapshots"))
        return send(201, { snapshotID: "snap:default", names: [] });
      if (url.pathname === "/files" && req.method === "POST") {
        l.uploads.push(body);
        return send(200, []);
      }
      if (url.pathname === "/files")
        return on.file
          ? on.file({ send, path: url.searchParams.get("path"), box })
          : send(404, { message: "does not exist" });
      if (url.pathname === "/process.Process/Start") {
        assert.equal(body.readUInt32BE(1), body.length - 5);
        const { process: p } = JSON.parse(body.subarray(5));
        l.commands.push(p);
        res.writeHead(200);
        return on.start
          ? on.start({ res, box, line: p.args.at(-1), envs: p.envs })
          : res.end(ended(0));
      }
      send(500, "unexpected");
    });
  });
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  t.after(() => {
    server.closeAllConnections();
    server.close();
    rmSync(root, { recursive: true, force: true });
  });
  const at = `http://127.0.0.1:${server.address().port}`;
  l.start = (...a) => {
    // A group of its own, so that a test can press Ctrl-C as a terminal does: for all of it.
    const child = spawn(BIN, a, {
      detached: true,
      cwd: src,
      env: { ...process.env, E2B_API_KEY: KEY, E2B_API_URL: at, E2B_SANDBOX_URL: at, TMPDIR: temp },
    });
    const r = { child, out: "", err: "" };
    child.stdout.on("data", (d) => {
      r.out += d;
    });
    child.stderr.on("data", (d) => {
      r.err += d;
    });
    r.end = new Promise((done) =>
      child.on("close", (status) => done({ status, out: r.out, err: r.err })),
    );
    return r;
  };
  l.run = (...a) => l.start(...a).end;
  /** Nothing may stay behind, there or here. */
  l.clean = () => {
    assert.deepEqual([...l.alive.keys()], [], "sandboxes left running");
    assert.deepEqual(readdirSync(temp), [], "files left behind");
  };
  return l;
}

const until = async (what, why) => {
  for (let i = 0; i < 500; i++) {
    if (what()) return;
    await new Promise((r) => setTimeout(r, 10));
  }
  assert.fail(`never happened: ${why}`);
};

test("all jobs are offline, including legacy --offline and retry paths", async (t) => {
  const l = await lab(t, { create: ({ send, make, n }) => (n === 1 ? send(503, "busy") : make()) });
  for (const args of [[], ["--offline"], ["--jobs", "2"]]) {
    const r = await l.run("run", ...args, "--", "blood build");
    assert.equal(r.status, 0, r.err);
  }
  assert.equal(l.orders.length, 5);
  for (const order of l.orders) {
    assert.equal(order.allow_internet_access, false);
    assert.equal(order.network.allowPublicTraffic, false);
    assert.deepEqual(order.network.dnsServers, []);
    assert.deepEqual(order.network.allowOut ?? [], []);
  }
  for (const command of l.commands) {
    assert.equal(command.cmd, "/usr/bin/unshare");
    assert.deepEqual(command.args.slice(0, -1), [
      "--user",
      "--map-current-user",
      "--net",
      "--keep-caps",
      "--",
      "/bin/bash",
      "-l",
      "-c",
    ]);
    assert.ok(command.args.at(-1).startsWith("ip link set lo up || exit 125\n"));
    assert.match(
      command.args.at(-1),
      /export BLOOD_CALLS=off BLOOD_OFFLINE=1 BLOOD_TOOLCHAIN_AUTO=0/,
    );
    assert.match(command.args.at(-1), /CARGO_NET_OFFLINE=true OTEL_SDK_DISABLED=true\n/);
  }
  l.clean();
});

test("output, errors and the exit code come through", async (t) => {
  const l = await lab(t, {
    start: ({ res }) => {
      res.write(said("stdout", "one\n"));
      res.write(said("stderr", "two\n"));
      res.end(ended(7));
    },
  });
  const r = await l.run("run", "--", "make", "it's here", "$HOME");
  assert.equal(r.status, 7);
  assert.equal(r.out, "one\n");
  assert.match(r.err, /^two\n/);
  assert.match(
    l.commands[0].args.at(-1),
    /\n'make' 'it'\\''s here' '\$HOME'$/,
    "several words are arguments, not shell text",
  );
  l.clean();
});

test("output shows while the command still runs, however it is cut", async (t) => {
  let go;
  const l = await lab(t, {
    start: ({ res }) => {
      const m = said("stdout", "early\n");
      res.write(m.subarray(0, 9));
      setTimeout(() => res.write(m.subarray(9)), 30);
      go = () => res.end(ended(0));
    },
  });
  const r = l.start("run", "--", "x");
  await until(() => r.out === "early\n", "early output");
  go();
  assert.equal((await r.end).status, 0);
  l.clean();
});

test("only committed files that were named leave this computer", async (t) => {
  const l = await lab(t);
  const git = (...a) =>
    execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.com", ...a], {
      cwd: l.src,
    });
  git("init", "-q");
  mkdirSync(join(l.src, "code"));
  writeFileSync(join(l.src, "code/a"), "committed\n");
  writeFileSync(join(l.src, "private"), "p\n");
  git("add", "-A");
  git("commit", "-qm", "start");
  writeFileSync(join(l.src, "code/a"), "edited\n");
  writeFileSync(join(l.src, "code/.env"), "KEY=1\n");
  assert.equal((await l.run("run", "--", "x")).status, 0);
  assert.equal(l.uploads.length, 0, "nothing without --send");
  assert.equal((await l.run("run", "--send", "code", "--", "x")).status, 0);
  writeFileSync(join(l.root, "got.tgz"), l.uploads[0]);
  const tar = (...a) => execFileSync("tar", a, { cwd: l.root, encoding: "utf8" });
  assert.deepEqual(
    tar("tzf", "got.tgz")
      .trim()
      .split("\n")
      .filter((p) => !p.endsWith("/")),
    ["code/a"],
  );
  assert.equal(tar("xzOf", "got.tgz", "code/a"), "committed\n");
  const bad = await l.run("run", "--send", "nowhere", "--", "x");
  assert.equal(bad.status, 125);
  assert.equal(l.orders.length, 2, "a bad request costs nothing");
  l.clean();
});

test("a busy server is asked again for the same sandbox", async (t) => {
  const l = await lab(t, { create: ({ send, make, n }) => (n === 1 ? send(503, "busy") : make()) });
  assert.equal((await l.run("run", "--", "x")).status, 0);
  assert.equal(l.orders.length, 2);
  assert.equal(l.orders[0].once, l.orders[1].once);
  l.clean();
});

test("when one of several cannot be made, the others are destroyed", async (t) => {
  const l = await lab(t, {
    create: ({ send, make, n }) => (n === 2 ? send(400, { message: "over your limit" }) : make()),
  });
  const r = await l.run("run", "--jobs", "3", "--", "x");
  assert.equal(r.status, 125);
  assert.match(r.err, /made 2 of 3 sandboxes: HTTP 400 .*over your limit/);
  assert.equal(l.commands.length, 0);
  l.clean();
});

test("a stream that breaks off is no success", async (t) => {
  const l = await lab(t, {
    start: ({ res }) => {
      res.write(said("stdout", "half"));
      setTimeout(() => res.destroy(), 50);
    },
  });
  const r = await l.run("run", "--", "x");
  assert.equal(r.status, 125);
  assert.match(r.err, /ended early/);
  l.clean();
});

test("an end without an exit code is no success either", async (t) => {
  const l = await lab(t, {
    start: ({ res }) =>
      res.end(frame({ error: { code: "deadline_exceeded", message: "too long" } }, 2)),
  });
  const r = await l.run("run", "--", "x");
  assert.equal(r.status, 125);
  assert.match(r.err, /deadline_exceeded: too long/);
  l.clean();
});

test("Ctrl-C destroys every sandbox", async (t) => {
  const l = await lab(t, { start: () => {} });
  const r = l.start("run", "--jobs", "3", "--", "sleep 1000");
  await until(() => l.commands.length === 3, "three commands");
  process.kill(-r.child.pid, "SIGINT");
  assert.equal((await r.end).status, 130);
  l.clean();
});

test("Ctrl-C while they are being made loses none", async (t) => {
  const l = await lab(t, { create: ({ make }) => setTimeout(make, 300) });
  const r = l.start("run", "--jobs", "2", "--", "x");
  await until(() => l.orders.length === 2, "two orders");
  process.kill(-r.child.pid, "SIGINT");
  assert.equal((await r.end).status, 130);
  assert.equal(l.made, 2);
  l.clean();
});

test("files come back for each job, and a missing one fails", async (t) => {
  const l = await lab(t, {
    file: ({ send, path, box }) =>
      path === "/o/a b&c" ? send(200, Buffer.from([0, 255, box.charCodeAt(3)])) : send(404, "{}"),
  });
  assert.equal(
    (await l.run("run", "--jobs", "2", "--get", "/o/a b&c=got/{job}", "--", "x")).status,
    0,
  );
  assert.deepEqual(readdirSync(join(l.src, "got")).sort(), ["0", "1"]);
  assert.equal(readFileSync(join(l.src, "got/0"))[1], 255);
  const r = await l.run("run", "--get", "/none=gone", "--", "x");
  assert.equal(r.status, 125);
  assert.match(r.err, /cannot copy \/none back: HTTP 404/);
  assert.ok(!existsSync(join(l.src, "gone")) && !existsSync(join(l.src, "gone.part")));
  const before = l.orders.length;
  assert.equal((await l.run("run", "--jobs", "2", "--get", "/a=same", "--", "x")).status, 125);
  assert.equal(l.orders.length, before, "refused before anything is made");
  l.clean();
});

test("a failed command keeps its exit code when its file is missing too", async (t) => {
  const l = await lab(t, { start: ({ res }) => res.end(ended(9)) });
  const r = await l.run("run", "--get", "/none=gone", "--", "x");
  assert.equal(r.status, 9);
  assert.match(r.err, /cannot copy \/none back/);
  l.clean();
});

test("jobs are told apart, and one failure fails them all", async (t) => {
  const l = await lab(t, {
    start: ({ res, envs }) => {
      res.write(said("stdout", `a${envs.JOB_INDEX}`));
      res.write(said("stdout", `${envs.X}\n`));
      res.end(ended(envs.JOB_INDEX === "1" ? 9 : 0));
    },
  });
  const r = await l.run("run", "--jobs", "2", "--env", 'X=1="2"\n', "--", "x");
  assert.equal(r.status, 1);
  assert.deepEqual(
    r.out
      .trim()
      .split("\n")
      .filter((x) => x.length > 4)
      .sort(),
    ['[0] a01="2"', '[1] a11="2"'],
  );
  l.clean();
});

test("a sandbox that cannot be destroyed is named", async (t) => {
  const l = await lab(t, { destroy: ({ send }) => send(400, "no") });
  const r = await l.run("run", "--", "x");
  assert.match(r.err, /could not destroy box0; try `e2b rm --all`/);
});

test("ls and rm see only our own", async (t) => {
  const l = await lab(t);
  l.alive.set("boxa", true);
  l.alive.set("boxb", true);
  assert.match((await l.run("ls")).out, /boxa.*\nboxb/);
  assert.equal(l.list, "owner=blood-e2b");
  assert.equal((await l.run("rm")).status, 125, "all must be said");
  assert.equal((await l.run("rm", "other")).status, 125);
  assert.equal((await l.run("rm", "boxa")).status, 0);
  assert.deepEqual([...l.alive.keys()], ["boxb"]);
  assert.equal((await l.run("rm", "--all")).status, 0);
  l.clean();
});

test("a snapshot is named in the result and the record", async (t) => {
  const l = await lab(t);
  const r = await l.run("run", "--snapshot", "--record", "r.json", "--", "x");
  assert.equal(r.status, 0);
  const record = JSON.parse(readFileSync(join(l.src, "r.json"), "utf8"));
  assert.equal(record.jobs[0].snapshot, "snap:default");
  assert.equal(record.command, "x");
  l.clean();
});
