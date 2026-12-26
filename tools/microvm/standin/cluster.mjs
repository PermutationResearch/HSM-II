// Several `microvm serve` processes as one cluster, on this host: each has a
// folder, an HTTP port and a member port of its own. Run by cluster.sh.
import { execFile, execFileSync, spawn, spawnSync } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import {
  existsSync,
  mkdirSync,
  openSync,
  readdirSync,
  readFileSync,
  cpSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { Agent, request } from "node:http";
import net from "node:net";
import { networkInterfaces } from "node:os";
import { promisify } from "node:util";
import { done, pause, step as timed } from "./steps.mjs";

const bin = process.env.MICROVM_BIN;
// Elections, and members that are given up, take seconds.
const step = (name, work) =>
  timed(
    name,
    async () => {
      try {
        await work();
      } finally {
        for (const one of nodes.values()) if (!one.process) start(one);
      }
    },
    120_000,
  );
const root = "/tmp/cluster-test";
const secret = randomBytes(24).toString("hex");
writeFileSync(`${root}/secret`, secret, { mode: 0o600 });
writeFileSync(`${root}/other-secret`, randomBytes(24).toString("hex"), { mode: 0o600 });

const nodes = new Map();
function node(n, more = [], secretFile = "secret") {
  const made = {
    n,
    name: `n${n}`,
    home: `${root}/n${n}`,
    http: 4100 + n,
    udp: 7100 + n,
    resp: 6400 + n,
    more,
    secretFile,
  };
  mkdirSync(made.home, { recursive: true, mode: 0o700 });
  nodes.set(made.name, made);
  return made;
}

function start(one) {
  const log = openSync(`${root}/${one.name}.log`, "a");
  const advertise = one.advertise ?? `127.0.0.1:${one.udp}`;
  const join = one.join ?? "127.0.0.1:7101,127.0.0.1:7102,127.0.0.1:7103";
  one.process = spawn(
    bin,
    [
      "serve",
      `--port=${one.http}`,
      `--cluster-listen=${one.listen ?? "127.0.0.1"}:${one.udp}`,
      // Told of none, it finds its own.
      ...(advertise ? [`--cluster-advertise=${advertise}`] : []),
      ...(join ? [`--join=${join}`] : []),
      `--cluster-secret-file=${root}/${one.secretFile}`,
      `--node-id=${one.name}`,
      `--resp-listen=127.0.0.1:${one.resp}`,
      `--bootstrap-expect=${one.expect ?? 3}`,
      ...one.more,
    ],
    { env: { ...process.env, MICROVM_HOME: one.home, ...one.env }, stdio: ["ignore", log, log] },
  );
}

// Waits for the end, so that a server started next finds its ports free.
function kill(one) {
  const { pid } = one.process;
  one.process.kill("SIGKILL");
  one.process = null;
  const ended = () => {
    try {
      return /^State:\s+[ZX]/m.test(readFileSync(`/proc/${pid}/status`, "utf8"));
    } catch {
      return true;
    }
  };
  while (!ended()) Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 10);
}

const keyOf = (file) => readFileSync(`${root}/n1/${file}`, "utf8").trim();
let user, admin;

async function call(one, method, path, headers = user, body) {
  const r = await fetch(`http://127.0.0.1:${one.http}${path}`, {
    method,
    headers,
    body: body === undefined || typeof body === "string" ? body : JSON.stringify(body),
    signal: AbortSignal.timeout(20_000),
  }).catch((e) => {
    console.log(
      `DIAG ${one.name} ${method} ${path} ${body ? JSON.stringify(body).slice(0, 200) : ""} ${e.message}`,
    );
    try {
      console.log(
        execFileSync(
          "sh",
          [
            "-c",
            `ps -eo pid,ppid,stat,wchan:20,etime,args | grep '[m]icrovm' | cut -c1-200; tail -15 ${one.home}/../*${one.name}*.log ${one.home}/*.log 2>/dev/null`,
          ],
          { encoding: "utf8" },
        ),
      );
    } catch {}
    throw e;
  });
  const text = await r.text();
  let json = null;
  try {
    json = JSON.parse(text);
  } catch {}
  return { status: r.status, text, json };
}

/** Commands in the Redis protocol on one connection; each answer as a string. */
function resp(one, commands, password = secret) {
  const all = password === null ? commands : [["AUTH", password], ...commands];
  return new Promise((ok, no) => {
    const socket = net.connect(one.resp, "127.0.0.1");
    let got = "";
    const timer = setTimeout(() => (socket.destroy(), no(new Error("resp: no answer"))), 10_000);
    const answers = () => {
      const out = [];
      let at = 0;
      while (out.length < all.length) {
        const end = got.indexOf("\r\n", at);
        if (end < 0) return null;
        const line = got.slice(at, end);
        at = end + 2;
        if (line.startsWith("$") && line !== "$-1") {
          const n = Number(line.slice(1));
          if (got.length < at + n + 2) return null;
          out.push(got.slice(at, at + n));
          at += n + 2;
        } else out.push(line);
      }
      return out;
    };
    socket.on("data", (d) => {
      got += d;
      const out = answers();
      if (!out) return;
      clearTimeout(timer);
      socket.destroy();
      ok(password === null ? out : out.slice(1));
    });
    socket.on("error", (e) => (clearTimeout(timer), no(e)));
    for (const words of all) {
      socket.write(
        `*${words.length}\r\n` + words.map((w) => `$${Buffer.byteLength(w)}\r\n${w}\r\n`).join(""),
      );
    }
  });
}

async function until(what, check, most = 30_000) {
  const end = Date.now() + most;
  let last;
  while (Date.now() < end) {
    try {
      const value = await check();
      if (value) return value;
    } catch (e) {
      last = e;
    }
    await pause(250);
  }
  throw new Error(`never: ${what}${last ? ` (${last.message})` : ""}`);
}

const members = async (one) => (await call(one, "GET", "/nodes", admin)).json;
const leaderSeenBy = async (one) => (await members(one))?.find((m) => m.leader)?.nodeID;
const assert = (yes, what) => {
  if (!yes) throw new Error(what);
};
const nodeOf = async (id, via) => {
  for (const m of await members(via)) {
    const all = (await call(via, "GET", `/nodes/${m.nodeID}`, admin)).json.sandboxes;
    if (all?.some((x) => x.sandboxId === id)) return nodes.get(m.nodeID);
  }
};
const tokens = new Map();
const envd = (id) => ({
  "E2b-Sandbox-Id": id,
  "E2b-Sandbox-Port": "49983",
  "X-Access-Token": tokens.get(id),
});
const writeIn = (via, id, path, text) => {
  const form = new FormData();
  form.append("file", new Blob([text]), path);
  return fetch(`http://127.0.0.1:${via.http}/files?path=${path}&username=root`, {
    method: "POST",
    headers: envd(id),
    body: form,
  });
};
const readIn = async (via, id, path) => {
  const r = await fetch(`http://127.0.0.1:${via.http}/files?path=${path}&username=root`, {
    headers: envd(id),
  });
  return r.ok ? await r.text() : `status ${r.status} ${await r.text()}`;
};
const create = (via, more = {}) =>
  call(via, "POST", "/sandboxes", user, { templateID: "base", timeout: 900, ...more });
const sha = (file) => createHash("sha256").update(readFileSync(file)).digest("hex");

// Small enough that a test can have an image that counts as large.
process.env.MICROVM_LARGE_TEMPLATE_MB = "1000";
const [n1, n2, n3] = [node(1), node(2), node(3)];
// Its first address answers nobody.
n3.advertise = `10.255.255.1:7103,127.0.0.1:7103`;
const n4 = node(4, ["--role=node", "--node-memory-mb=256", "--node-cpus=1"]);

// An image that only the first node has, mostly a hole.
mkdirSync(`${n1.home}/images/base`, { recursive: true });
writeFileSync(
  `${n1.home}/images/base/about.json`,
  '{"of":"stand-in","key":"x","env":[],"folder":"","user":"","entry":[],"command":[]}',
);
execFileSync("truncate", ["-s", "64M", `${n1.home}/images/base/disk`]);
execFileSync(
  "dd",
  ["of=" + `${n1.home}/images/base/disk`, "bs=1", "seek=33554432", "conv=notrunc"],
  {
    input: "in the middle of a hole",
    stdio: ["pipe", "ignore", "ignore"],
  },
);

for (const one of nodes.values()) start(one);

await step("four servers are one cluster, with one leader, bootstrapped once", async () => {
  await until("the key", () => existsSync(`${root}/n1/admin-key`));
  user = { "X-API-KEY": await until("the key", () => keyOf("key")) };
  admin = { "X-Admin-Token": keyOf("admin-key") };
  const all = await until("four nodes and a leader", async () => {
    const m = await members(n1);
    return m?.length === 4 && m.every((x) => x.status === "ready") && m.some((x) => x.leader) && m;
  });
  for (const one of [n2, n3, n4]) {
    await until(`${one.name} agrees`, async () => {
      const theirs = await members(one);
      return (
        theirs?.length === 4 &&
        theirs.every((x) => x.clusterID === all[0].clusterID && x.clusterID) &&
        theirs.find((x) => x.leader)?.nodeID === all.find((x) => x.leader).nodeID
      );
    });
  }
  assert(all.find((x) => x.nodeID === "n4").role === "node", "n4 is a node only");
  // The address of n3 that answers is told first, once it has been heard.
  await until("the working address first", async () => {
    const found = (await members(n1)).find((x) => x.nodeID === "n3").addresses;
    return found[0] === "127.0.0.1:7103" && found[1] === "10.255.255.1:7103";
  });
});

await step("a member with another secret, and a forged request, are refused", async () => {
  const stranger = node(5, [], "other-secret");
  start(stranger);
  await pause(3_000);
  assert(
    (await members(n1)).every((m) => m.nodeID !== "n5"),
    "the stranger was let in",
  );
  kill(stranger);
  nodes.delete("n5");
  for (const headers of [
    {},
    { "x-microvm-peer": `${Math.floor(Date.now() / 1000)}.${"0".repeat(64)}` },
  ]) {
    const r = await call(n1, "GET", "/node/v1/list?in=images&id=base", headers);
    assert(r.status === 401, `the node API answered ${r.status}`);
  }
  const r = await call(
    n1,
    "POST",
    "/sandboxes",
    { ...user, "x-microvm-peer": "1.ab" },
    { templateID: "base" },
  );
  assert(r.status === 401, `a forged create got ${r.status}`);
});

await step("the store speaks the Redis protocol, to who knows the secret", async () => {
  assert((await resp(n2, [["GET", "a"]], null))[0].startsWith("-NOAUTH"), "no password was asked");
  assert((await resp(n2, [["PING"]], "wrong"))[0].startsWith("-NOAUTH"), "a wrong password passed");
  const got = await resp(n2, [
    ["PING"],
    ["SET", "a", "one"],
    ["SET", "a", "two", "NX"],
    ["GET", "a"],
    ["EXISTS", "a"],
    ["SET", "b", "x", "PX", "300"],
    ["DEL", "a"],
    ["GET", "a"],
    ["SET", "a", "three", "XX"],
  ]);
  const want = ["+PONG", "+OK", "$-1", "one", ":1", "+OK", ":1", "$-1", "$-1"];
  assert(JSON.stringify(got) === JSON.stringify(want), JSON.stringify(got));
  // Before the secret a command is short; after it, long.
  const eleven = ["EXISTS", ..."abcdefghij"];
  assert((await resp(n2, [eleven], null))[0].startsWith("-ERR Protocol error"), "it was taken");
  assert(
    (await resp(n2, [["EXISTS", ..."abcdefghijklmnopqrstuvwxyz"]]))[0].startsWith(":"),
    "not all",
  );
  // Several keys at once, and Redis's words for what is wrong.
  const more = await resp(n2, [
    ["SET", "k1", "1"],
    ["SET", "k2", "2"],
    ["EXISTS", "k1", "k2", "k1", "none"],
    ["DEL", "k1", "k2", "none"],
    ["EXISTS", "k1", "k2"],
    ["FLUSHALL"],
    ["GET"],
    ["SET", "k1", "v", "EX", "0"],
    ["SET", "k1", "v", "EX", "soon"],
    ["SET", "k1", "v", "NX", "XX"],
    ["AUTH", "someone", "x"],
  ]);
  assert(
    JSON.stringify(more) ===
      JSON.stringify([
        "+OK",
        "+OK",
        ":3",
        ":2",
        ":0",
        "-ERR unknown command 'FLUSHALL'",
        "-ERR wrong number of arguments for 'get' command",
        "-ERR invalid expire time in 'set' command",
        "-ERR value is not an integer or out of range",
        "-ERR syntax error",
        "-WRONGPASS invalid username-password pair or user is disabled.",
      ]),
    JSON.stringify(more),
  );
  await pause(500);
  // Through a node that keeps no log.
  assert((await resp(n4, [["GET", "b"]]))[0] === "$-1", "the key did not run out");
  assert((await resp(n4, [["SET", "c", "from the node"]]))[0] === "+OK", "a node could not write");
  assert((await resp(n1, [["GET", "c"]]))[0] === "from the node", "the write is not there");
});

let box;
await step("a sandbox lands on another node, which gets the image without its holes", async () => {
  for (const id of ["n1", "n4"])
    await call(n2, "POST", `/nodes/${id}`, admin, { status: "draining" });
  const r = await create(n2);
  assert(r.status === 201, r.text);
  box = r.json.sandboxID;
  tokens.set(box, r.json.envdAccessToken);
  const at = await nodeOf(box, n1);
  assert(at === n2 || at === n3, `it is on ${at?.name}`);
  const name = at.name;
  const theirs = (await call(n1, "GET", `/nodes/${name}`, admin)).json;
  const one = theirs.sandboxes.find((x) => x.sandboxId === box);
  assert(one.state === "running" && one.templateId && one.startedAtMs > 0, JSON.stringify(one));
  // A member's counts and builds come with what it says of itself.
  await until("its counts", async () => {
    const said = (await members(n1)).find((m) => m.nodeID === name);
    return said.createSuccesses >= 1;
  });
  assert(Array.isArray(theirs.cachedBuilds), JSON.stringify(theirs));
  const disk = `${at.home}/images/base/disk`;
  assert(sha(disk) === sha(`${n1.home}/images/base/disk`), "the image differs");
  assert(
    statSync(disk).blocks * 512 < 4 * 1024 * 1024,
    `it takes ${statSync(disk).blocks * 512} bytes`,
  );
  assert(
    readFileSync(`${at.home}/log.jsonl`, "utf8").includes("image base came from n1"),
    "no transfer is logged",
  );
  for (const id of ["n1", "n4"]) await call(n2, "POST", `/nodes/${id}`, admin, { status: "ready" });
});

await step("every server reaches it, and lists the sandboxes of all nodes", async () => {
  const at = await nodeOf(box, n1);
  const other = [n1, n2, n3].find((x) => x !== at);
  const wrote = await writeIn(other, box, "/tmp/kept", "from another server");
  assert(
    wrote.ok,
    `the write was refused: ${wrote.status} ${await wrote.text()} (on ${at.name}, via ${other.name})`,
  );
  for (const one of [n1, n2, n3, n4]) {
    assert(
      (await readIn(one, box, "/tmp/kept")) === "from another server",
      `${one.name} cannot read it`,
    );
    const r = await call(one, "GET", `/sandboxes/${box}`);
    assert(r.status === 200 && r.json.sandboxID === box, `${one.name}: ${r.status} ${r.text}`);
  }
  const second = (await create(n3)).json.sandboxID;
  const listed = (await call(n4, "GET", "/v2/sandboxes")).json.map((x) => x.sandboxID);
  assert(listed.includes(box) && listed.includes(second), JSON.stringify(listed));
  assert((await call(n4, "DELETE", `/sandboxes/${second}`)).status === 204, "not removed");
  await until(
    "it is gone everywhere",
    async () => (await call(n1, "GET", `/sandboxes/${second}`)).status === 404,
  );
});

await step("placement keeps to what a node can run and has room for", async () => {
  const bucket = await create(n1, {
    vmonS3Mounts: [{ bucket: "b", prefix: "", path: "/data", mode: "ro" }],
  });
  assert(bucket.status === 503 && bucket.text.includes("sandbox_no_compatible_node"), bucket.text);
  for (const id of ["n1", "n2", "n3"])
    await call(n1, "POST", `/nodes/${id}`, admin, { status: "draining" });
  // Drained nodes are emptied onto the only one left, which has room for one.
  await until("the sandbox to move", async () => (await nodeOf(box, n1)) === n4, 60_000);
  const full = await create(n1);
  assert(
    full.status === 503 && full.text.includes("sandbox_capacity_unavailable"),
    `${full.status} ${full.text} ${JSON.stringify(await members(n1))}`,
  );
  assert(
    (await call(n1, "POST", "/nodes/n4", admin, { status: "resting" })).status === 400,
    "a made-up status",
  );
  assert(
    (await call(n1, "POST", "/nodes/n9", admin, { status: "draining" })).status === 404,
    "a made-up node",
  );
});

await step("a burst of creates is spread over the nodes", async () => {
  for (const id of ["n1", "n2", "n3"])
    await call(n1, "POST", `/nodes/${id}`, admin, { status: "ready" });
  const made = [];
  for (let i = 0; i < 6; i++) made.push((await create(n1)).json.sandboxID);
  const on = [];
  for (const id of made) on.push(await nodeOf(id, n1));
  assert(new Set(on).size >= 2, `all on one: ${on}`);
  for (const id of made) await call(n1, "DELETE", `/sandboxes/${id}`);
  for (const id of ["n1", "n2", "n3"])
    await call(n1, "POST", `/nodes/${id}`, admin, { status: "draining" });
});

// Creates counted as waited for, which a placement holds against a node.
const busy = async (ones) => {
  for (const one of ones) {
    const id = one.name;
    const sets = [];
    for (let i = 0; i < 20; i++) sets.push(["SET", `flight/${id}/t${i}`, "1", "EX", "60"]);
    await resp(n1, sets);
  }
};
const calm = async (ones) => {
  for (const one of ones) {
    const id = one.name;
    await resp(n1, [["DEL", ...Array.from({ length: 20 }, (_, i) => `flight/${id}/t${i}`)]]);
  }
};
const landsOn = async (more) => {
  const made = await create(n1, more);
  assert(made.status === 201, made.text);
  const at = await nodeOf(made.json.sandboxID, n1);
  await call(n1, "DELETE", `/sandboxes/${made.json.sandboxID}`);
  return at;
};
const status = async (ones, to) => {
  for (const one of ones) await call(n1, "POST", `/nodes/${one.name}`, admin, { status: to });
};

await step("creates that are waited for count against their node", async () => {
  await status([n1, n2, n3], "ready");
  await busy([n1, n2, n4]);
  for (let i = 0; i < 3; i++) {
    const at = await landsOn();
    assert(at === n3, `not on the free one: ${at?.name}`);
  }
  await calm([n1, n2, n4]);
});

await step("a large image is copied ahead, and no create waits for a copy", async () => {
  cpSync(`${n1.home}/images/base`, `${n1.home}/images/big`, { recursive: true });
  execFileSync("truncate", ["-s", "1500M", `${n1.home}/images/big/filler`]);
  const others = [n2, n3];
  await until("the others to have it", () =>
    others.every((x) => existsSync(`${x.home}/images/big/filler`)),
  );
  // Once in ten minutes: taken away, it is not fetched again, and a create goes
  // to who has it, however busy that one is said to be.
  for (const x of [...others, n4]) rmSync(`${x.home}/images/big`, { recursive: true, force: true });
  await pause(1500);
  await busy([n1]);
  const at = await landsOn({ templateID: "big" });
  assert(at === n1, `it was copied for the create: ${at?.name}`);
  await calm([n1]);
  rmSync(`${n1.home}/images/big`, { recursive: true });
});

await step("a build runs on the node that is best for it", async () => {
  await status([n1, n2], "draining");
  const made = await call(n1, "POST", "/v3/templates", user, { name: "placed" });
  const at = `/templates/placed/builds/${made.json.buildID}`;
  const started = await call(n1, "POST", `/v2${at}`, user, {
    fromImage: "base",
    steps: [{ type: "RUN", args: ["echo placed"] }],
  });
  assert(started.status === 202, started.text);
  assert(existsSync(`${n3.home}/builds/${made.json.buildID}/context`), "it does not run on n3");
  assert(!existsSync(`${n1.home}/builds/${made.json.buildID}/context`), "it runs where asked");
  const over = await until(
    "it to end",
    async () => {
      const got = (await call(n1, "GET", `${at}/status`)).json;
      return got.status === "ready" || got.status === "error" ? got : false;
    },
    90_000,
  );
  assert(over.status === "ready", JSON.stringify(over));
  await status([n1, n2, n3], "draining");
});

const stateOf = async (via, id) => (await call(via, "GET", `/sandboxes/${id}`)).json?.state;

await step("a drained node's sandbox goes on elsewhere with its disk", async () => {
  const moved = await readIn(n1, box, "/tmp/kept");
  assert(moved === "from another server", `the file did not move: ${moved}`);
  for (const id of ["n1", "n2", "n3"])
    await call(n1, "POST", `/nodes/${id}`, admin, { status: "ready" });
  await call(n1, "POST", "/nodes/n4", admin, { status: "draining" });
  const at = await until(
    "it to leave n4",
    async () => {
      const x = await nodeOf(box, n1);
      return x && x !== n4 && x;
    },
    60_000,
  );
  await until("n4 to be empty", () => !existsSync(`${n4.home}/machines/${box}`));
  assert(existsSync(`${at.home}/machines/${box}`), "it is not where the route says");
  assert((await readIn(n2, box, "/tmp/kept")) === "from another server", "the file is lost");
  assert((await stateOf(n1, box)) === "running", "it does not run");
  // A paused one is moved too, and stays paused.
  const asleep = (await create(n1)).json.sandboxID;
  const paused = await call(n1, "POST", `/sandboxes/${asleep}/pause`);
  assert(paused.status === 204, paused.text);
  const was = await nodeOf(asleep, n1);
  await call(n1, "POST", `/nodes/${was.name}`, admin, { status: "draining" });
  await until(
    "the paused one moves",
    async () => {
      const x = await nodeOf(asleep, n1);
      return x && x !== was && !existsSync(`${was.home}/machines/${asleep}`);
    },
    60_000,
  );
  assert((await stateOf(n2, asleep)) === "paused", "it was woken");
  assert((await call(n2, "DELETE", `/sandboxes/${asleep}`)).status === 204, "not removed");
  await call(n1, "POST", `/nodes/${was.name}`, admin, { status: "ready" });
  const events = (await call(n4, "GET", `/events/sandboxes/${box}`)).text;
  assert(!events.includes("orphaned"), events);
  await call(n1, "POST", "/nodes/n4", admin, { status: "ready" });
});

await step("the leader is killed during writes, and no acknowledged write is lost", async () => {
  const leader = nodes.get(await leaderSeenBy(n1));
  const writer = [n1, n2, n3].find((x) => x !== leader);
  const acked = [];
  let failed = 0;
  let stop = false;
  const writing = (async () => {
    for (let i = 0; !stop; i++) {
      try {
        const [said] = await resp(writer, [["SET", `w${i}`, `v${i}`]]);
        if (said === "+OK") acked.push(i);
        else failed++;
      } catch {
        failed++;
      }
    }
  })();
  await until("some writes", () => acked.length > 5);
  const before = acked.length;
  kill(leader);
  await until("writes again", () => acked.length > before + 20, 30_000);
  stop = true;
  await writing;
  const got = [];
  for (let at = 0; at < acked.length; at += 50) {
    got.push(
      ...(await resp(
        writer,
        acked.slice(at, at + 50).map((i) => ["GET", `w${i}`]),
      )),
    );
  }
  const lost = acked.filter((i, k) => got[k] !== `v${i}`);
  assert(lost.length === 0, `lost ${lost.length} of ${acked.length}: ${lost.slice(0, 5)}`);
  console.log(`     ${acked.length} acknowledged, ${failed} refused`);
  const next = await leaderSeenBy(writer);
  assert(next && next !== leader.name, `the leader is ${next}`);
  start(leader);
  await until("it is back", async () => (await members(writer)).every((m) => m.status === "ready"));
});

await step(
  "the sandbox of a node that is gone is given up, and ended when it returns",
  async () => {
    const at = await until("the sandbox", () => nodeOf(box, n1));
    const other = [n1, n2, n3].find((x) => x !== at);
    kill(at);
    await until(
      "it is given up",
      async () => (await call(other, "GET", `/sandboxes/${box}`)).status === 404,
      40_000,
    );
    const events = await Promise.all(
      [n1, n2, n3]
        .filter((x) => x !== at)
        .map(async (x) => (await call(x, "GET", `/events/sandboxes/${box}`)).text),
    );
    assert(
      events.some((e) => e.includes("orphaned")),
      events.join(" "),
    );
    start(at);
    await until("its machine is ended", () => !existsSync(`${at.home}/machines/${box}`), 30_000);
  },
);

const cli = (one, ...words) =>
  execFileSync(bin, words, { env: { ...process.env, MICROVM_HOME: one.home } })
    .toString()
    .trim();

await step("teams, keys, templates and events made on one server are on all", async () => {
  await until("all are there", async () => (await members(n1)).every((m) => m.status === "ready"));
  // Keys enough that their file is larger than one value of the store.
  const team = cli(n2, "team", "create", "blue");
  for (let i = 0; i < 60; i++) cli(n2, "team", "key", team, `many-${i}`);
  const key = { "X-API-KEY": cli(n2, "team", "key", team, "first") };
  const listed = (one, headers) => call(one, "GET", "/sandboxes", headers);
  await until("the key on another", async () => (await listed(n3, key)).status === 200);
  assert(statSync(`${n3.home}/keys.json`).size > 16_384, "the keys fit in one value");
  assert((await listed(n1, { "X-API-KEY": "e2b_nobody" })).status === 401, "any key opens");
  const made = await call(n1, "POST", "/v3/templates", user, { name: "shared-one" });
  assert(made.status === 202, `${made.status} ${made.text}`);
  await until("the template on another", async () =>
    (await call(n3, "GET", "/templates", user)).text.includes("shared-one"),
  );
  const box = (await create(n2)).json.sandboxID;
  await until("its event on every server", async () => {
    for (const one of [n1, n2, n3]) {
      const said = (await call(one, "GET", `/events/sandboxes/${box}`)).text;
      if (!said.includes("lifecycle.created")) return false;
    }
    return true;
  });
  assert((await call(n1, "DELETE", `/sandboxes/${box}`)).status === 204, "not removed");

  const leader = nodes.get(await leaderSeenBy(n1));
  const [one, two] = [n1, n2, n3].filter((x) => x !== leader);
  kill(leader);
  await until("the key without the leader", async () => (await listed(one, key)).status === 200);
  const late = await until("a key is made", () => ({
    "X-API-KEY": cli(one, "team", "key", team, "late"),
  }));
  await until("the late key on another", async () => (await listed(two, late)).status === 200);
  start(leader);
  await until("the returned one knows it", async () => (await listed(leader, late)).status === 200);
});

const later = (one, ...words) =>
  promisify(execFile)(bin, words, {
    env: { ...process.env, MICROVM_HOME: one.home, MICROVM_PASSWORD: secret },
  }).then((r) => r.stdout.trim());

await step("many changes at once from several servers, and none is lost", async () => {
  await until("all are there", async () => (await members(n1)).every((m) => m.status === "ready"));
  const servers = [n1, n2, n3];
  const team = cli(n1, "team", "create", "many");
  const own = { "X-API-KEY": cli(n1, "team", "key", team, "mine") };
  await until("its key on all", async () =>
    (await Promise.all(servers.map((x) => call(x, "GET", "/secrets", own)))).every(
      (r) => r.status === 200,
    ),
  );
  const each = [0, 1, 2, 3, 4, 5, 6, 7];
  const changes = servers.flatMap((x) => each.map((i) => `${x.name}-${i}`));
  const at = (name) => nodes.get(name.split("-")[0]);
  const [keys, teams] = await Promise.all([
    Promise.all(changes.map((name) => later(at(name), "team", "key", team, name))),
    Promise.all(changes.map((name) => later(at(name), "team", "create", `t-${name}`))),
    Promise.all(
      changes.map((name) => later(at(name), "user", "create", `${name}@example.test`, team)),
    ),
    Promise.all(
      changes.map(async (name) => {
        const events = ["sandbox.lifecycle.created"];
        const hook = { name, events, url: "http://127.0.0.1:9/", signatureSecret: `hook-${name}` };
        const r = await call(at(name), "POST", "/events/webhooks", own, hook);
        assert(r.status === 201, `webhook ${name}: ${r.status} ${r.text}`);
      }),
    ),
    Promise.all(
      changes.map(async (name) => {
        const r = await call(at(name), "POST", "/secrets", own, { name, value: `v-${name}` });
        assert(r.status === 201, `secret ${name}: ${r.status} ${r.text}`);
      }),
    ),
  ]);
  for (const one of servers) {
    await until(`all on ${one.name}`, async () => {
      const listed = await Promise.all(
        keys.map((k) => call(one, "GET", "/secrets", { "X-API-KEY": k })),
      );
      const made = cli(one, "team", "list");
      const people = cli(one, "user", "list").split("\n");
      const hooks = (await call(one, "GET", "/events/webhooks", own)).json;
      const held = (await call(one, "GET", "/secrets?limit=100", own)).text;
      return (
        listed.every((r) => r.status === 200) &&
        teams.every((id) => made.includes(id)) &&
        changes.every((name) => people.includes(`${name}@example.test`)) &&
        changes.every((name) => hooks.some((h) => h.name === name)) &&
        changes.every((name) => held.includes(`"${name}"`))
      );
    });
    // What holds secrets is sealed where it travels, and a secret also at rest.
    const file = readFileSync(`${one.home}/t/${team}/secrets/n1-0.json`, "utf8");
    assert(file.includes("sealed1:") && !file.includes("v-n1-0"), "a secret is kept as it is");
  }
  const log = readdirSync(`${n1.home}/cluster`)
    .filter((f) => statSync(`${n1.home}/cluster/${f}`).isFile())
    .map((f) => readFileSync(`${n1.home}/cluster/${f}`, "latin1"))
    .join("");
  assert(!log.includes("hook-n2-3") && !log.includes("v-n2-3"), "the store holds it as it is");
});

await step("what one server holds is reached through every one", async () => {
  const servers = [n1, n2, n3];
  const team = cli(n1, "team", "create", "holds");
  const own = { "X-API-KEY": cli(n1, "team", "key", team, "mine") };
  const ok = (one) => call(one, "GET", "/volumes", own).then((r) => r.status === 200);
  await until("its key on all", async () => (await Promise.all(servers.map(ok))).every(Boolean));
  const box = async (via, more = {}) => {
    const r = await call(via, "POST", "/sandboxes", own, {
      templateID: "base",
      timeout: 900,
      ...more,
    });
    assert(r.status === 201, `sandbox: ${r.status} ${r.text}`);
    return r.json.sandboxID;
  };
  const whose = async (id) => {
    for (const m of await members(n1)) {
      const said = (await call(n1, "GET", `/nodes/${m.nodeID}`, admin)).json.sandboxes;
      if (said?.some((x) => x.sandboxId === id)) return m.nodeID;
    }
  };
  const machines = (one) => {
    try {
      return readdirSync(`${one.home}/t/${team}/machines`);
    } catch {
      return [];
    }
  };

  // A volume of one server.
  const kept = await call(n2, "POST", "/volumes", own, { name: "kept" });
  assert(kept.status === 201, "no volume");
  const id = kept.json.volumeID;
  const again = await call(n3, "POST", "/volumes", own, { name: "Kept" });
  assert(again.status === 409, `the same name twice: ${again.status} ${again.text}`);
  await until("it is listed on another", async () =>
    (await call(n1, "GET", "/volumes", own)).text.includes("kept"),
  );
  const token = (await call(n3, "GET", `/volumes/${id}`, own)).json.token;
  const wrote = await call(
    n1,
    "PUT",
    `/volumecontent/${id}/file?path=/a`,
    { Authorization: `Bearer ${token}` },
    "from n1",
  );
  assert(wrote.status < 300, `written: ${wrote.status} ${wrote.text}`);
  assert(readFileSync(`${n2.home}/t/${team}/volumes/${id}/a`, "utf8") === "from n1", "elsewhere");
  const user_of_it = await box(n1, { volumeMounts: [{ path: "/mnt/kept", name: "kept" }] });
  assert((await whose(user_of_it)) === "n2", "it is not where its volume is");
  assert((await call(n3, "DELETE", `/sandboxes/${user_of_it}`, own)).status === 204, "not ended");
  assert((await call(n3, "DELETE", `/volumes/${id}`, own)).status === 204, "not removed");
  const localID = await until("the name is free", async () => {
    const made = await call(n3, "POST", "/volumes", own, { name: "kept" });
    return made.status === 201 && made.json.volumeID;
  });

  // With one folder for the volumes that all servers see, no volume is one
  // server's: another removes it and makes it anew while its maker is down.
  // Every one that may be given a volume, the one that only runs sandboxes too.
  const all_of_them = [n1, n2, n3, n4];
  // What a killed server had started goes too: who answers an open connection
  // keeps the settings it started with, and a member holds its port a moment.
  const restart = async (env) => {
    for (const one of all_of_them) {
      if (one.process) {
        execFileSync("sh", ["-c", `pkill -KILL -P ${one.process.pid}; true`]);
        kill(one);
      }
      one.env = env;
    }
    await pause(1_000);
    for (const one of all_of_them) start(one);
    await until("all are back", async () => (await members(n1)).every((m) => m.status === "ready"));
    // What is remembered of the members is read before there is a leader again.
    await until(
      "there is a leader again",
      async () => (await resp(n2, [["SET", "restarted", "yes"]]))[0] === "+OK",
    );
  };
  try {
    await restart({ MICROVM_VOLUMES_DIR: `${root}/pool`, VMON_SHARED_VOLUMES: "true" });
    const pooled = await call(n2, "POST", "/volumes", own, { name: "pooled" });
    assert(pooled.status === 201, `no pooled: ${pooled.text}`);
    kill(n2);
    // It may have been the leader: another is elected first.
    await until("another removes it", async () => {
      const removed = await call(n3, "DELETE", `/volumes/${pooled.json.volumeID}`, own);
      assert(
        removed.status === 204,
        `remove pooled volume: HTTP ${removed.status} ${removed.text}`,
      );
      return true;
    });
    const anew = await call(n3, "POST", "/volumes", own, { name: "pooled" });
    assert(anew.status === 201, `made anew: ${anew.status} ${anew.text}`);
    // A name or ID from a node-local volume cannot refer to the shared pool.
    const names = await call(n3, "GET", "/volumes", own);
    assert(
      names.status === 200 && !names.json.some((v) => v.name === "kept"),
      "local name leaked into the shared pool",
    );
    const local = await call(n3, "GET", `/volumes/${localID}`, own);
    assert(local.status === 404, `local ID in the shared pool: HTTP ${local.status}`);
    // Another team's first, in the folder that is there by now.
    const beside = await call(n3, "POST", "/volumes", user, { name: "beside" });
    assert(beside.status === 201, `beside: ${beside.status} ${beside.text}`);
  } finally {
    await restart(undefined);
  }

  // A snapshot of one server.
  const source = await box(n2);
  const at = await whose(source);
  const other = servers.find((x) => x.name !== at);
  const saved = await call(other, "POST", `/sandboxes/${source}/snapshots`, own, { name: "saved" });
  assert(saved.status === 201, `snapshot: ${saved.status} ${saved.text}`);
  for (const one of servers) {
    await until(`the snapshot on ${one.name}`, async () =>
      (await call(one, "GET", "/snapshots", own)).text.includes("saved"),
    );
  }
  const from = await box(other, { templateID: "saved" });
  assert((await whose(from)) === at, "it is not where its snapshot is");

  // A build of one server.
  const made = (await call(n2, "POST", "/v3/templates", own, { name: "built" })).json;
  const where = `/templates/built/builds/${made.buildID}`;
  const begun = await call(n2, "POST", `/v2${where}`, own, { fromImage: "base", steps: [] });
  assert(begun.status === 202, `build: ${begun.status} ${begun.text}`);
  await until(
    "ready, as another says",
    async () => (await call(n3, "GET", `${where}/status`, own)).json.status === "ready",
    60_000,
  );
  await until("its record and log there", async () => {
    const r = await call(n1, "GET", `${where}/logs`, own);
    return r.status === 200 && existsSync(`${n1.home}/t/${team}/builds/${made.buildID}/log`);
  });

  // A sign-in on one server, renewed on another.
  await later(n1, "user", "create", "signs@example.test", team);
  const form = (one, path, fields) =>
    fetch(`http://127.0.0.1:${one.http}${path}`, {
      method: "POST",
      body: new URLSearchParams(fields),
      redirect: "manual",
    });
  const next = "http://localhost:4567/cb";
  const inn = await until("signed in", async () => {
    const r = await form(n1, "/docs/api/cli", {
      next,
      email: "signs@example.test",
      password: secret,
    });
    return r.status === 302 && r;
  });
  const first = new URL(inn.headers.get("location")).searchParams.get("refreshToken");
  const second = await until("renewed on another", async () => {
    const r = await form(n3, "/auth/token", { grant_type: "refresh_token", refresh_token: first });
    return r.status === 200 && r.json();
  });
  const spent = await form(n2, "/auth/token", {
    grant_type: "refresh_token",
    refresh_token: first,
  });
  assert(spent.status === 400, `a spent token: ${spent.status}`);
  await until("its family too", async () => {
    const r = await form(n1, "/auth/token", {
      grant_type: "refresh_token",
      refresh_token: second.refresh_token,
    });
    return r.status === 400;
  });

  // The team goes, and with it its sandboxes on every server.
  // Placement is by chance among the emptier ones, so ask until two have some.
  const spread = () => [...nodes.values()].filter((x) => machines(x).length).length > 1;
  for (let i = 0; i < 12 && !spread(); i++) {
    await box(servers[i % servers.length]);
    await new Promise((done_) => setTimeout(done_, 500));
  }
  assert(spread(), "all on one server");
  // Without --force, what another server runs of the team stops it too.
  for (const one of servers) {
    let refused = "";
    try {
      cli(one, "team", "delete", team);
    } catch (e) {
      refused = String(e.stderr);
    }
    assert(/sandbox/.test(refused), `${one.name}: ${refused}`);
  }
  // The counts of what went are those of every server.
  const going = [...nodes.values()].reduce((n, x) => n + machines(x).length, 0);
  const ended = await call(n1, "DELETE", `/admin/teams/${team}?force=true`, admin);
  assert(ended.status === 200 && ended.json.killedSandboxes === going, `${going}: ${ended.text}`);
  await until("none left", () => [...nodes.values()].every((x) => machines(x).length === 0));
  await until(
    "its key opens nothing",
    async () => (await call(n3, "GET", "/sandboxes", own)).status === 401,
  );
});

// A server's upkeep looks at one team's folders at a time, and must not take
// another team's sandboxes for ones that have gone.
await step("a team's sandboxes stay through the servers' upkeep", async () => {
  await until("all are there", async () => (await members(n1)).every((m) => m.status === "ready"));
  const team = cli(n1, "team", "create", "kept");
  const own = { "X-API-KEY": cli(n1, "team", "key", team, "mine") };
  const made = [];
  for (const one of [n1, n2, n3, n1, n2, n3]) {
    made.push(
      await until("a sandbox", async () => {
        const r = await call(one, "POST", "/sandboxes", own, { templateID: "base", timeout: 900 });
        return r.status === 201 && r.json.sandboxID;
      }),
    );
  }
  // A node has no keys: the members that have them say for which team they ask,
  // under their proof, which a caller cannot make.
  const posing = await fetch(`http://127.0.0.1:${n4.http}/sandboxes`, {
    headers: { "x-microvm-team": `=${team}`, "x-microvm-peer": "1.abc" },
  });
  assert(posing.status === 401, `a made-up proof: ${posing.status}`);
  // One of them on the node, which knows the team by its folder alone.
  const moved = await call(n2, "POST", `/admin/sandboxes/${made[0]}/migrate`, admin, {
    nodeID: "n4",
  });
  assert(moved.status === 200, `migrate to the node: ${moved.status} ${moved.text}`);
  assert(moved.json.nodeID === "n4" && moved.json.sandboxID === made[0], moved.text);
  const onNode = await until("it is on the node", () =>
    readdirSync(`${n4.home}/t/${team}/machines`).includes(made[0]),
  );
  assert(onNode, "not on the node");
  // Upkeep comes round every two seconds.
  for (let i = 0; i < 16; i++) {
    const seen = (await call(n2, "GET", "/sandboxes", own)).json.map((x) => x.sandboxID);
    const lost = made.filter((id) => !seen.includes(id));
    assert(lost.length === 0, `after ${i / 2} s, gone: ${lost}`);
    const one = await call(n3, "GET", `/sandboxes/${made[0]}`, own);
    assert(one.status === 200, `the one on the node: ${one.status} ${one.text}`);
    await new Promise((done_) => setTimeout(done_, 500));
  }
  // In parts, the sandboxes of all the nodes come once each.
  const paged = [];
  let next = "";
  do {
    const more = next ? `&nextToken=${encodeURIComponent(next)}` : "";
    const at = `http://127.0.0.1:${n2.http}/v2/sandboxes?limit=2${more}`;
    const r = await fetch(at, { headers: own });
    const part = await r.json();
    assert(r.status === 200 && part.length <= 2, `a part: ${r.status}`);
    paged.push(...part.map((x) => x.sandboxID));
    next = r.headers.get("x-next-token");
  } while (next && paged.length <= made.length);
  assert([...paged].sort().join() === [...made].sort().join(), `in parts: ${paged}`);
  // A member that cannot be asked is named: the answer is never short unsaid.
  const all = async (path, headers = admin, method = "GET") => {
    const r = await fetch(`http://127.0.0.1:${n2.http}${path}`, { method, headers });
    return { missing: r.headers.get("x-microvm-missing"), body: await r.json() };
  };
  const asks = () =>
    Promise.all([
      all("/sandboxes", own),
      all("/v2/sandboxes", own),
      all(`/sandboxes/metrics?sandbox_ids=${made.join(",")}`, own),
      all("/admin/sandboxes"),
      all("/admin/sandboxes/running-counts"),
    ]);
  const first = (await asks()).map((x) => x.missing);
  assert(
    first.every((x) => x === null),
    `all are there, and these are named: ${first} of ${JSON.stringify((await members(n2)).map((m) => [m.nodeID, m.status, m.role]))}`,
  );
  const metrics = (await asks())[2].body.sandboxes;
  assert(
    made.every((id) => metrics[id]),
    `metrics of ${Object.keys(metrics)} only`,
  );
  kill(n3);
  try {
    await until("every answer names it", async () =>
      (await asks()).every((x) => x.missing === "n3"),
    );
    const killed = await all(`/admin/teams/${team}/sandboxes/kill`, admin, "POST");
    assert(killed.missing === "n3" && String(killed.body.missing) === "n3", JSON.stringify(killed));
  } finally {
    start(n3);
  }
  await until("all are there", async () => (await members(n1)).every((m) => m.status === "ready"));
  cli(n1, "team", "delete", team, "--force");
  await until("none left", () =>
    [...nodes.values()].every((x) => {
      try {
        return readdirSync(`${x.home}/t/${team}/machines`).length === 0;
      } catch {
        return true;
      }
    }),
  );
});

await step("the operator sees and moves the sandboxes of every server", async () => {
  await until("all are there", async () => (await members(n1)).every((m) => m.status === "ready"));
  const team = cli(n1, "team", "create", "watched");
  const own = { "X-API-KEY": cli(n1, "team", "key", team, "mine") };
  const ids = await until("three sandboxes", async () => {
    const made = [];
    for (const one of [n1, n2, n3]) {
      const r = await call(one, "POST", "/sandboxes", own, { templateID: "base", timeout: 900 });
      assert(r.status === 201, `${r.status} ${r.text}`);
      made.push(r.json.sandboxID);
    }
    return made;
  });
  const asked = async (method, path, body) => await call(n2, method, path, admin, body);
  // A node keeps no keys: who brings one is passed to a member that does.
  const through = await call(n4, "GET", "/sandboxes", own);
  assert(
    through.status === 200 && ids.every((id) => through.json.some((x) => x.sandboxID === id)),
    `asked at the node: ${through.status} ${through.text}`,
  );
  const wrong = await call(n4, "GET", "/sandboxes", { "X-API-KEY": "e2b_0000" });
  assert(wrong.status === 401, `a wrong key at the node: ${wrong.status}`);
  // `list --everywhere` asks the server on this computer for all of them.
  const everywhere = () =>
    spawnSync(bin, ["list", "--everywhere"], {
      env: {
        ...process.env,
        MICROVM_HOME: n2.home,
        MICROVM_API_URL: `http://127.0.0.1:${n2.http}`,
      },
      encoding: "utf8",
    });
  const listed = everywhere();
  assert(
    listed.status === 0 && ids.every((id) => listed.stdout.includes(id)) && listed.stderr === "",
    `list --everywhere: ${listed.status} ${listed.stdout} ${listed.stderr}`,
  );
  // A sandbox of a server that is not of the cluster: it is named.
  await resp(n2, [["SET", "sbx/nowhere", "ghost"]]);
  const unknown = await call(n2, "GET", "/admin/sandboxes", admin);
  const short = everywhere();
  await resp(n2, [["DEL", "sbx/nowhere"]]);
  assert(unknown.status === 200, `${unknown.status} ${unknown.text}`);
  assert(/did not answer: ghost/.test(short.stderr), `unknown owner: ${short.stderr}`);
  const all = (await asked("GET", "/admin/sandboxes")).json.map((x) => x.sandboxID);
  assert(
    ids.every((id) => all.includes(id)),
    `not all of them: ${all}`,
  );
  const counts = (await asked("GET", "/admin/sandboxes/running-counts")).json;
  assert(counts[team] === 3, JSON.stringify(counts));
  assert((await asked("GET", `/admin/sandboxes/${ids[0]}`)).status === 200, "not found");
  const where = async (id) => {
    for (const m of await members(n1)) {
      const said = (await call(n1, "GET", `/nodes/${m.nodeID}`, admin)).json.sandboxes;
      if (said?.some((x) => x.sandboxId === id)) return m.nodeID;
    }
  };
  const from = await where(ids[0]);
  const to = ["n1", "n2", "n3"].find((x) => x !== from);
  const moved = await asked("POST", `/admin/sandboxes/${ids[0]}/migrate`, { nodeID: to });
  assert(
    moved.status === 200 && moved.json.nodeID === to,
    `migrate: ${moved.status} ${moved.text}`,
  );
  await until("it is there", async () => (await where(ids[0])) === to);
  // Asked for the node that has it, it stays.
  const again = await asked("POST", `/admin/sandboxes/${ids[0]}/migrate`, { nodeID: to });
  assert(again.status === 200 && again.json.state === "running", again.text);
  const said = (await asked("GET", "/admin/cluster")).json;
  assert(said.members.length >= 4, JSON.stringify(said.members));
  const one = said.members.find((m) => m.id === "n1");
  assert(
    one.roles.driver && one.raft.leader && one.raft.term > 0 && one.hostname && one.clusterURL,
    JSON.stringify(one),
  );
  assert(one.node.memoryMB > 0 && Date.parse(one.startedAt) > 0, JSON.stringify(one));
  assert(said.members.find((m) => m.id === "n4").raft === null, "a node has no part in the log");
  assert(said.history.at(-1).nodes === 4, JSON.stringify(said.history.at(-1)));
  const teams = (await asked("GET", "/admin/teams")).json;
  const watched = teams.find((t) => t.teamID === team);
  assert(watched.sandboxes.running === 3, `of all servers: ${JSON.stringify(watched)}`);
  assert(
    said.changes.some((line) => line.endsWith("n2 alive")),
    JSON.stringify(said.changes),
  );
  await until("the team's history on every server", async () => {
    for (const one of [n1, n2, n3]) {
      const most = await call(
        one,
        "GET",
        `/teams/${team}/metrics/max?metric=concurrent_sandboxes`,
        own,
      );
      if (most.json?.value !== 3) return false;
    }
    return true;
  });
  const [doomed] = (await call(n3, "GET", "/sandboxes", own)).json;
  const killed = await asked("POST", `/admin/teams/${team}/sandboxes/kill`);
  assert(killed.json?.killedCount === 3, killed.text);
  // Whichever server is asked, it is known as killed.
  for (const one of [n1, n2, n3]) {
    const known = await call(one, "GET", `/admin/sandboxes/${doomed.sandboxID}`, admin);
    assert(
      known.json?.state === "killed" && known.json.teamID === team,
      `${one.name} ${known.text}`,
    );
  }
  await until(
    "none left",
    async () => (await call(n3, "GET", "/sandboxes", own)).json.length === 0,
  );
  // A connection opened before a restart cannot keep using the credentials
  // of the previous listener after it is gone.
  const agent = new Agent({ keepAlive: true, maxSockets: 1 });
  const onConnection = () =>
    new Promise((resolve, reject) => {
      const req = request(
        `http://127.0.0.1:${n3.http}/nodes`,
        {
          headers: admin,
          agent,
          signal: AbortSignal.timeout(5000),
        },
        (response) => {
          response.resume();
          response.on("end", () => resolve(response.statusCode));
          response.on("error", reject);
        },
      );
      req.on("error", reject);
      req.end();
    });
  try {
    assert((await onConnection()) === 200, "the original member did not answer");
    kill(n3);
    const stopped = await onConnection().catch((error) => {
      if (["ECONNRESET", "ECONNREFUSED", "EPIPE"].includes(error.code)) return true;
      throw error;
    });
    assert(stopped === true, `a worker answered HTTP ${stopped} after its listener stopped`);
  } finally {
    agent.destroy();
  }
  // So is a member that answers, but not with what was asked for.
  n3.env = { MICROVM_ADMIN_TOKEN: "admin_of-another-mind" };
  start(n3);
  try {
    await until("the member that refuses is named", async () => {
      // A stale membership report and a closed socket also produce a
      // missing member. Require a response from the replacement itself.
      const refused = await fetch(`http://127.0.0.1:${n3.http}/nodes`, {
        headers: { ...admin, connection: "close" },
        signal: AbortSignal.timeout(5000),
      });
      await refused.text();
      assert(refused.status === 401, `the new member returned HTTP ${refused.status}`);
      const view = await members(n2);
      assert(
        view.length === 4 && view.every((m) => m.status === "ready"),
        view.map((m) => `${m.nodeID} ${m.status}`).join(", "),
      );
      const list = everywhere();
      assert(
        list.status === 0 && /did not answer: n3/.test(list.stderr),
        `list exited ${list.status}, expected n3 missing: ${list.stderr}`,
      );
      return true;
    });
  } finally {
    kill(n3);
    delete n3.env;
    start(n3);
  }
  // Says which of the two did not come, and what n3 wrote.
  await until("all are there again", async () => {
    const seen = (await members(n1)).map((m) => `${m.nodeID} ${m.status}`);
    const said = everywhere().stderr;
    if (said === "" && seen.every((m) => m.endsWith(" ready"))) return true;
    const log = readFileSync(`${root}/n3.log`, "utf8").slice(-400);
    throw new Error(`${seen}; ${said}; n3: ${log}`);
  });
});

await step("a member that is cut off refuses writes, and catches up when it is back", async () => {
  await until("all are there", async () => (await members(n1)).every((m) => m.status === "ready"));
  const cut = [n1, n2, n3].find((x) => x.name !== "n1") && nodes.get(await leaderSeenBy(n1));
  const rest = [n1, n2, n3].filter((x) => x !== cut);
  const rules = ["--dport", "--sport"].map((end) => [
    "INPUT",
    "-p",
    "udp",
    end,
    String(cut.udp),
    "-j",
    "DROP",
  ]);
  for (const rule of rules) execFileSync("iptables", ["-I", ...rule]);
  try {
    await until(
      "the majority writes",
      async () => (await resp(rest[0], [["SET", "apart", "majority"]]))[0] === "+OK",
    );
    await until("the minority knows", async () => !(await leaderSeenBy(cut)), 20_000);
    const [said] = await resp(cut, [["SET", "apart", "minority"]]);
    assert(said.startsWith("-ERR"), `the minority said ${said}`);
    const [read] = await resp(cut, [["GET", "apart"]]);
    assert(read.startsWith("-ERR"), `the minority answered a read: ${read}`);
    const made = await create(cut);
    assert(made.status === 503, `the minority made a sandbox: ${made.status} ${made.text}`);
    assert((await create(rest[1])).status === 201, "the majority makes no sandbox");
    // What cannot read the store says that it cannot serve.
    assert((await call(cut, "GET", "/health", {})).status === 503, "the minority says it is well");
    assert((await call(rest[1], "GET", "/health", {})).status === 204, "the majority is unwell");
  } finally {
    for (const rule of rules) execFileSync("iptables", ["-D", ...rule]);
  }
  await until(
    "it is back",
    async () => (await resp(cut, [["GET", "apart"]]))[0] === "majority",
    30_000,
  );
});

// The server and the programs it started, gone at once, as when a host stops. Its
// machines go on, as they would on a host that only lost its network.
const vanish = (one) => {
  try {
    execFileSync("pkill", ["-9", "-P", String(one.process.pid)]);
  } catch {}
  kill(one);
};
const ready = (via) =>
  until(
    "all are ready and the drivers agree on a writable leader",
    async () => {
      const all = await members(via);
      if (all?.length !== 4 || !all.every((m) => m.status === "ready")) return false;
      // Gossip can report every node ready while the drivers are still
      // electing a leader after a partition. Verify the write path too.
      const leader = all.find((m) => m.leader)?.nodeID;
      if (!leader) return false;
      const peers = [n1, n2, n3].filter((one) => one !== via);
      const leaders = await Promise.all(peers.map(leaderSeenBy));
      if (!leaders.every((id) => id === leader)) return false;
      return (await resp(via, [["SET", "cluster-ready", leader, "PX", "1000"]]))[0] === "+OK";
    },
    60_000,
  );
const memberOf = async (via, one) => (await members(via)).find((m) => m.nodeID === one.name);
const newSandbox = async (via, more) => {
  const made = await create(via, more);
  assert(made.status === 201, made.text);
  tokens.set(made.json.sandboxID, made.json.envdAccessToken);
  return made.json.sandboxID;
};
const others = (...not) => [n1, n2, n3].filter((x) => !not.includes(x));

// A sandbox with so much to copy that a move takes a while, on its way from one
// server to another.
const moving = async () => {
  await ready(n1);
  const id = await newSandbox(n1);
  const from = await until("its node", () => nodeOf(id, n1));
  assert((await writeIn(n1, id, "/tmp/kept", "still here")).ok, "cannot write");
  execFileSync("dd", [
    "if=/dev/urandom",
    `of=${from.home}/machines/${id}/ballast`,
    "bs=1M",
    "count=600",
  ]);
  const to = others(from)[0];
  const via = others(from, to)[0];
  const answer = call(via, "POST", `/admin/sandboxes/${id}/migrate`, admin, {
    nodeID: to.name,
  }).catch((e) => ({ status: 0, text: e.message }));
  const part = `${to.home}/machines/.incoming-${id}`;
  for (let i = 0; !existsSync(`${part}/ballast`); i++) {
    assert(i < 2000, "nothing comes");
    await pause(5);
  }
  return { id, from, to, via, part, answer };
};

await step("the server that takes a sandbox goes in the middle, and it stays", async () => {
  const { id, from, to, via, part } = await moving();
  vanish(to);
  await until("it runs where it was", async () => (await stateOf(via, id)) === "running", 90_000);
  assert(!existsSync(`${from.home}/machines/${id}/moving`), "it is still marked as moving");
  assert((await readIn(via, id, "/tmp/kept")) === "still here", "its file is lost");
  assert((await nodeOf(id, via)) === from, "the route is elsewhere");
  start(to);
  await until("the half copy is swept", () => !existsSync(part));
  await ready(n1);
  assert(!existsSync(`${to.home}/machines/${id}`), "there are two of it");
  assert((await call(n1, "DELETE", `/sandboxes/${id}`)).status === 204, "not removed");
});

await step("the server that gives a sandbox goes in the middle, and it is given up", async () => {
  const { id, from, to, via, part, answer } = await moving();
  vanish(from);
  assert((await answer).status !== 200, "the move is told to have worked");
  await until(
    "it is given up",
    async () => (await call(via, "GET", `/sandboxes/${id}`)).status === 404,
    60_000,
  );
  await until("the half copy is gone", () => !existsSync(part));
  assert(!existsSync(`${to.home}/machines/${id}`), "a part of it was taken for it");
  start(from);
  await until("its machine is ended", () => !existsSync(`${from.home}/machines/${id}`), 60_000);
});

await step("a server that is stopped has a minute to be back with its sandboxes", async () => {
  await ready(n1);
  const id = await newSandbox(n1);
  const at = await until("its node", () => nodeOf(id, n1));
  const via = others(at)[0];
  const stop = async () => {
    const gone = new Promise((ok) => at.process.once("exit", ok));
    at.process.kill("SIGTERM");
    await gone;
    at.process = null;
    await until(
      "it is told as stopping",
      async () => (await memberOf(via, at)).status === "shutting_down",
      5_000,
    );
  };
  await stop();
  await pause(10_000);
  const kept = await call(via, "GET", `/sandboxes/${id}`);
  assert(kept.status !== 404, `it was given up at once: ${kept.status} ${kept.text}`);
  start(at);
  await ready(via);
  assert((await stateOf(via, id)) === "running", "it does not run");
  await stop();
  const since = Date.now();
  await until(
    "it is given up",
    async () => (await call(via, "GET", `/sandboxes/${id}`)).status === 404,
    100_000,
  );
  assert(Date.now() - since > 50_000, `given up after ${Date.now() - since} ms`);
  start(at);
  await until("its machine is ended", () => !existsSync(`${at.home}/machines/${id}`));
});

await step("a sandbox that is about to end stays on a node that is drained", async () => {
  await ready(n1);
  const short = await newSandbox(n1, { timeout: 55 });
  const at = await until("its node", () => nodeOf(short, n1));
  await call(n1, "POST", `/nodes/${at.name}`, admin, { status: "draining" });
  await pause(8_000);
  assert((await nodeOf(short, n1)) === at, "it was moved");
  await call(n1, "POST", `/nodes/${at.name}`, admin, { status: "ready" });
  await call(n1, "DELETE", `/sandboxes/${short}`);
});

await step("an image comes from another that has it when the first is gone", async () => {
  await ready(n1);
  for (const one of [n1, n2])
    cpSync(`${n1.home}/images/base`, `${one.home}/images/twice`, { recursive: true });
  await pause(3_000);
  for (const one of [n1, n2, n4])
    await call(n3, "POST", `/nodes/${one.name}`, admin, { status: "draining" });
  vanish(n1);
  const made = await create(n3, { templateID: "twice" });
  assert(made.status === 201, made.text);
  const log = readFileSync(`${n3.home}/log.jsonl`, "utf8");
  assert(log.includes("image twice from n1"), "the first was not tried");
  await call(n3, "DELETE", `/sandboxes/${made.json.sandboxID}`);
  start(n1);
  for (const one of [n1, n2, n4])
    await until("ready again", async () => {
      await call(n3, "POST", `/nodes/${one.name}`, admin, { status: "ready" });
      return true;
    });
});

await step("a build whose server is gone has failed", async () => {
  await ready(n1);
  for (const one of [n1, n2, n4])
    await call(n1, "POST", `/nodes/${one.name}`, admin, { status: "draining" });
  const made = await call(n1, "POST", "/v3/templates", user, { name: "lost" });
  const at = `/templates/lost/builds/${made.json.buildID}`;
  const started = await call(n1, "POST", `/v2${at}`, user, {
    fromImage: "base",
    steps: [{ type: "RUN", args: ["sleep 90"] }],
  });
  assert(started.status === 202, started.text);
  await until("it runs on n3", () => existsSync(`${n3.home}/builds/${made.json.buildID}/context`));
  vanish(n3);
  const over = await until(
    "it is told to have failed",
    async () => {
      const got = (await call(n1, "GET", `${at}/status`)).json;
      return got?.status === "error" && got;
    },
    60_000,
  );
  assert(over.reason.message.includes("is gone"), JSON.stringify(over));
  start(n3);
  for (const one of [n1, n2, n4])
    await call(n1, "POST", `/nodes/${one.name}`, admin, { status: "ready" });
});

await step("a member that is long gone is no longer told of", async () => {
  await ready(n1);
  kill(n2);
  n2.env = { MICROVM_CLUSTER_FORGET_S: "8" };
  start(n2);
  await ready(n1);
  await ready(n2);
  kill(n4);
  await until("n2 forgets it", async () => !(await memberOf(n2, n4)), 30_000);
  assert((await memberOf(n1, n4)).status === "dead", "n1 does not keep it for its hour");
  delete n2.env;
  start(n4);
  await until("it is heard of again", () => memberOf(n2, n4));
  kill(n2);
  start(n2);
  await ready(n1);
});

await step(
  "a server told of others waits for them, and one told of no address finds its own",
  async () => {
    // A network of the host's own: the test machine has a link-local one alone.
    execFileSync("ip", ["link", "add", "lan0", "type", "dummy"]);
    execFileSync("ip", ["addr", "add", "10.77.0.1/24", "dev", "lan0"]);
    execFileSync("ip", ["link", "set", "lan0", "up"]);
    writeFileSync(`${root}/n1/secret2`, randomBytes(24).toString("hex"), { mode: 0o600 });
    const [first, late] = [node(7, [], "n1/secret2"), node(8, [], "n1/secret2")];
    Object.assign(first, { listen: "0.0.0.0", advertise: "", join: "", expect: 1 });
    Object.assign(late, { join: `127.0.0.1:${first.udp}`, expect: 1 });
    const token = () => ({ "X-Admin-Token": keyOf("../n8/admin-key") });
    start(late);
    // Its page: it is not well, as long as it has no store.
    await until("it answers", async () => (await call(late, "GET", "/", {})).status === 200);
    await pause(5_000);
    const alone = (await call(late, "GET", "/nodes", token())).json;
    assert(alone.length === 1 && !alone[0].leader, "it started a cluster of its own");
    start(first);
    const both = await until("one cluster", async () => {
      const all = (await call(late, "GET", "/nodes", token())).json;
      return all.length === 2 && all.some((m) => m.leader) && all;
    });
    assert(both[0].clusterID === both[1].clusterID, JSON.stringify(both));
    const own = Object.values(networkInterfaces())
      .flat()
      .filter((a) => a.family === "IPv4" && !a.internal)
      .map((a) => `${a.address}:${first.udp}`);
    const told = both.find((m) => m.nodeID === "n7").addresses;
    assert(
      told.some((a) => own.includes(a)) && !told.some((a) => a.startsWith("127.")),
      `${told} of ${own}`,
    );
    for (const one of [first, late]) {
      kill(one);
      nodes.delete(one.name);
    }
  },
);

await step(
  "separate gossip listeners discover peers and replicate through the cluster ports",
  async () => {
    const password = randomBytes(24).toString("hex");
    writeFileSync(`${root}/gossip-secret`, password, { mode: 0o600 });
    const first = node(9, ["--gossip-listen=127.0.0.1:7209"], "gossip-secret");
    const second = node(10, [], "gossip-secret");
    first.expect = second.expect = 2;
    first.join = second.join = "";
    first.env = { VMON_GOSSIP_LISTEN: "invalid" };
    second.env = { VMON_GOSSIP_LISTEN: "127.0.0.1:7210", VMON_JOIN: "127.0.0.1:7209" };
    try {
      start(first);
      start(second);
      await until("the two drivers elect a leader", async () => {
        const token = { "X-Admin-Token": keyOf("../n9/admin-key") };
        const views = await Promise.all(
          [first, second].map((one) => call(one, "GET", "/nodes", token)),
        );
        const leader = views[0].json?.find((m) => m.leader)?.nodeID;
        return (
          leader &&
          views.every(
            ({ json }) =>
              json?.length === 2 &&
              json.find((m) => m.leader)?.nodeID === leader &&
              json.every(
                (m) =>
                  m.status === "ready" &&
                  m.addresses.includes(`127.0.0.1:${nodes.get(m.nodeID).udp}`),
              ),
          )
        );
      });
      const wrote = await resp(first, [["SET", "split", "replicated"]], password);
      assert(wrote[0] === "+OK", `write through first driver: ${wrote[0]}`);
      const read = await resp(second, [["GET", "split"]], password);
      assert(read[0] === "replicated", `read through second driver: ${read[0]}`);
    } finally {
      for (const one of [first, second]) {
        if (one.process) kill(one);
        nodes.delete(one.name);
      }
    }
  },
);

// vibemon's published node API, called as a vibemon driver calls it: with the
// cluster's secret as a bearer token.
const bearer = { Authorization: `Bearer ${secret}`, "Content-Type": "application/json" };
const nodeApi = (one, method, path, body, headers = bearer) =>
  call(one, method, `/node/v1${path}`, headers, body);
const expect = async (status, one, method, path, body) => {
  const r = await nodeApi(one, method, path, body);
  assert(r.status === status, `${method} ${path}: ${r.status} ${r.text}`);
  return r.json;
};
const bytes = async (one, path, headers = {}) => {
  const r = await fetch(`http://127.0.0.1:${one.http}/node/v1${path}`, {
    headers: { ...bearer, ...headers },
  });
  return { status: r.status, body: Buffer.from(await r.arrayBuffer()), headers: r.headers };
};
const eight = (n) => {
  const b = Buffer.alloc(8);
  b.writeBigUInt64BE(BigInt(n));
  return b;
};
// A file of a manifest is its extents, and its digest is over them.
const checkFile = (file, sent) => {
  const h = createHash("sha256");
  let at = 0;
  for (const [offset, len] of file.extents) {
    h.update(eight(offset))
      .update(eight(len))
      .update(sent.subarray(at, at + len));
    at += len;
  }
  assert(at === sent.length, `${file.path}: ${sent.length} bytes, extents of ${at}`);
  assert(h.update(eight(file.size)).digest("hex") === file.sha256, `${file.path}: another digest`);
};
// The status of an upgraded request, and what came over it after `send`.
const tunnel = (one, id, port, send) =>
  new Promise((ok, no) => {
    const socket = net.connect(one.http, "127.0.0.1");
    let got = "";
    let sent = false;
    socket.setTimeout(15_000, () => (socket.destroy(), no(new Error(`tunnel: ${got}`))));
    socket.on("data", (d) => {
      got += d;
      // A refusal is whole once its JSON is; the connection is kept for more.
      if (!sent && !got.startsWith("HTTP/1.1 101") && got.endsWith("}")) socket.destroy();
      if (!sent && got.startsWith("HTTP/1.1 101") && got.includes("\r\n\r\n")) {
        sent = true;
        socket.write(send);
      }
    });
    socket.on("close", () => ok(got));
    socket.on("error", no);
    socket.write(
      `GET /node/v1/sandboxes/${id}/tunnel/${port} HTTP/1.1\r\nHost: 127.0.0.1:${one.http}\r\n` +
        `Authorization: Bearer ${secret}\r\nConnection: Upgrade\r\nUpgrade: vmon-tunnel\r\n\r\n`,
    );
  });

await step("every published node route refuses a caller without the cluster's secret", async () => {
  const table = readFileSync(new URL("../node_routes.blood", import.meta.url), "utf8")
    .split("NODE_ROUTES: [str; ")[1]
    .split("\n]")[0];
  const routes = [...table.matchAll(/"([A-Z]+) ([^"]+)"/g)];
  assert(routes.length === Number(table.split("]")[0]), `${routes.length} routes read`);
  for (const [, method, pattern] of routes) {
    const path = `/${pattern.replaceAll("**", "x").replaceAll("*", "x")}`;
    for (const headers of [{}, { Authorization: `Bearer ${"0".repeat(48)}` }]) {
      const r = await nodeApi(
        n1,
        method === "ANY" ? "GET" : method,
        path,
        ["POST", "PUT"].includes(method) ? "{}" : undefined,
        headers,
      );
      assert(r.status === 401 && r.json?.code === "unauthorized", `${method} ${path}: ${r.status}`);
    }
  }
});

await step("a sandbox is made, used, paused and moved by the published node routes", async () => {
  await ready(n1);
  const ends = Date.now() + 600_000;
  const none = "00000000-0000-0000-0000-000000000000";
  const made = await expect(201, n1, "POST", "/sandboxes", {
    sandboxId: "idriven",
    teamId: "driver-team",
    templateId: "base",
    buildId: none,
    vcpus: 1,
    memoryMb: 128,
    diskMb: 64,
    endAtMs: ends,
    init: { envVars: { SAID: "by the driver" }, envdAccessToken: "driver-token" },
    network: { allowOut: [], denyOut: [], egressProxy: null, rules: {} },
    volumeMounts: [],
    coldBoot: false,
  });
  assert(made.state === "running" && made.teamId === "driver-team", JSON.stringify(made));
  assert(made.endAtMs === ends && made.memoryMb === 128, JSON.stringify(made));
  tokens.set("idriven", "driver-token");
  assert(
    (await writeIn(n2, "idriven", "/tmp/kept", "driven")).ok,
    "its token is not the one given",
  );
  const all = await expect(200, n1, "GET", "/sandboxes");
  assert(
    all.some((x) => x.sandboxId === "idriven"),
    JSON.stringify(all),
  );
  assert((await expect(200, n1, "GET", "/sandboxes/idriven")).templateId === "base", "no template");
  const gone = await nodeApi(n1, "GET", "/sandboxes/inothere");
  assert(gone.status === 404 && gone.json.code === "not_found", gone.text);
  await expect(409, n1, "POST", "/sandboxes", { sandboxId: "idriven", endAtMs: ends });
  await expect(204, n1, "POST", "/sandboxes/idriven/deadline", { endAtMs: ends + 60_000 });
  assert((await expect(200, n1, "GET", "/sandboxes/idriven")).endAtMs === ends + 60_000, "not set");
  await expect(204, n1, "PUT", "/sandboxes/idriven/network", {
    allowOut: ["example.com"],
    denyOut: ["0.0.0.0/0"],
    egressProxy: null,
    rules: { "example.com": [{ headers: { "X-From": "driver" } }] },
  });
  const samples = await expect(200, n1, "GET", "/sandboxes/idriven/metrics");
  assert(samples.at(-1).memTotal > 0 && samples.at(-1).timestampMs > 0, JSON.stringify(samples));
  const lines = await expect(200, n1, "GET", "/sandboxes/idriven/logs?direction=forward");
  assert(
    lines.every((l) => l.timestampMs > 0 && l.level && l.message),
    JSON.stringify(lines),
  );
  const started = await expect(201, n1, "POST", "/sandboxes/idriven/processes", {
    cmd: "/bin/sh",
    args: ["-c", "echo started >/tmp/by-process"],
  });
  assert(started.pid > 0, JSON.stringify(started));
  await until("it has run", async () =>
    (await readIn(n1, "idriven", "/tmp/by-process")).startsWith("started"),
  );
  await expect(201, n1, "POST", "/sandboxes/idriven/processes", {
    cmd: "/bin/sh",
    args: ["-c", "exec python3 -m http.server 4321 --bind 127.0.0.1"],
    cwd: "/tmp",
  });
  const answer = await until("an answer through the tunnel", async () => {
    const got = await tunnel(
      n1,
      "idriven",
      4321,
      "GET /by-process HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    );
    return got.includes(" 200 OK") && got;
  });
  assert(answer.includes("started"), `through the tunnel: ${answer}`);
  const closed = await tunnel(n1, "idriven", 1, "");
  assert(closed.startsWith("HTTP/1.1 502") && closed.includes("port_closed"), closed);
  await expect(409, n1, "GET", "/sandboxes/idriven/handover");
  const snapshot = await expect(200, n1, "POST", "/sandboxes/idriven/snapshot", {
    buildId: "bsnap",
    templateId: "tsnap",
    memory: true,
  });
  assert(snapshot.buildId === "bsnap" && snapshot.hasSnapshot, JSON.stringify(snapshot));

  const paused = await expect(200, n1, "POST", "/sandboxes/idriven/pause", { memory: true });
  assert(paused.state === "paused", JSON.stringify(paused));
  await expect(409, n1, "POST", "/sandboxes/idriven/processes", { cmd: "/bin/true" });
  // One 64 KiB hole followed by "ab". Pin the reference ExtentHasher
  // digest independently of the generic JS manifest checker below.
  const vector = `${n1.home}/machines/idriven/sparse-vector`;
  writeFileSync(vector, Buffer.concat([Buffer.alloc(65536), Buffer.from("ab")]));
  const handover = await expect(200, n1, "GET", "/sandboxes/idriven/handover");
  const sparse = handover.files.find((f) => f.path === "paused/sparse-vector");
  assert(
    sparse?.sha256 === "dd0213fa6c915a3f5617318d9b6a253c6fbffa972633acd32c6c8adb7167f9ff",
    `unexpected sparse extent digest: ${JSON.stringify(sparse)}`,
  );
  assert(
    handover.files.some((f) => f.path.startsWith("paused/")),
    JSON.stringify(handover),
  );
  for (const file of handover.files) {
    const got = await bytes(n1, `/sandboxes/idriven/handover/${file.path}`);
    assert(got.status === 200, `${file.path}: ${got.status}`);
    checkFile(file, got.body);
  }
  rmSync(vector);
  assert((await bytes(n1, "/sandboxes/idriven/handover/paused/no-such")).status === 404, "served");
  const woken = await expect(200, n1, "POST", "/sandboxes/idriven/resume", {
    endAtMs: ends,
    init: { envdAccessToken: "driver-token" },
    network: { allowOut: [], denyOut: [], rules: {} },
    volumeMounts: [],
    coldBoot: false,
  });
  assert(woken.state === "running", JSON.stringify(woken));
  assert((await readIn(n1, "idriven", "/tmp/kept")) === "driven", "its file is lost");

  await expect(200, n1, "POST", "/sandboxes/idriven/pause", { memory: true });
  await expect(409, n1, "POST", "/sandboxes/idriven/adopt", { source: "n2" });
  await expect(502, n2, "POST", "/sandboxes/idriven/adopt", { source: "nnone" });
  const adopted = await expect(200, n2, "POST", "/sandboxes/idriven/adopt", { source: "n1" });
  assert(adopted.state === "paused" && adopted.teamId === "driver-team", JSON.stringify(adopted));
  // The source's copy is dropped with the move; asking again does no harm.
  await expect(204, n1, "DELETE", "/sandboxes/idriven/paused");
  await expect(200, n2, "POST", "/sandboxes/idriven/resume", {
    endAtMs: ends,
    init: {},
    volumeMounts: [],
    coldBoot: false,
  });
  await expect(409, n2, "DELETE", "/sandboxes/idriven/paused");
  await expect(204, n2, "DELETE", "/sandboxes/idriven");
  await expect(404, n2, "GET", "/sandboxes/idriven");
  // The retired machine has no live route or process, only node history.
  const log = "/sandboxes/idriven/logs";
  const last = await expect(200, n2, "GET", log + "?search=machine&limit=0&level=INFO");
  assert(last.length === 1 && last[0].message.includes("machine"), JSON.stringify(last));
  assert((await expect(200, n2, "GET", log + "?cursor=0")).length === 0, "ignored zero cursor");
  const history = await expect(200, n2, "GET", "/sandboxes/idriven/metrics");
  assert(Array.isArray(history), JSON.stringify(history));
  await expect(404, n2, "POST", "/sandboxes/idriven/processes", { cmd: "/bin/true" });
});

await step("builds, their files and volumes by the published node routes", async () => {
  await ready(n1);
  const hash = "a".repeat(64);
  mkdirSync(`${root}/context`, { recursive: true });
  writeFileSync(`${root}/context/sent.txt`, "sent ahead");
  execFileSync("tar", ["-cf", `${root}/context.tar`, "-C", `${root}/context`, "sent.txt"]);
  const archive = readFileSync(`${root}/context.tar`);
  const put = await fetch(`http://127.0.0.1:${n1.http}/node/v1/files/tdriven/${hash}`, {
    method: "PUT",
    headers: bearer,
    body: archive,
  });
  assert(put.status === 204, `${put.status} ${await put.text()}`);
  const back = await bytes(n1, `/files/tdriven/${hash}`);
  assert(back.body.equals(archive), "another archive came back");

  await expect(202, n1, "POST", "/builds", {
    buildId: "bdriven",
    templateId: "tdriven",
    teamId: "driver-team",
    from: { kind: "image", image: "base", registry: null },
    steps: [
      { type: "COPY", args: ["sent.txt", "/copied.txt"], filesHash: hash, force: false },
      { type: "RUN", args: ["echo built by the driver"], filesHash: null, force: false },
    ],
    startCmd: null,
    readyCmd: null,
    vcpus: 1,
    memoryMb: 128,
    diskMb: 64,
    fileSources: [],
    force: false,
  });
  const over = await until(
    "the build to end",
    async () => {
      const got = await expect(200, n1, "GET", "/builds/bdriven");
      return ["ready", "error"].includes(got.status) && got;
    },
    90_000,
  );
  assert(over.status === "ready", JSON.stringify(over));
  assert(over.logs.length === over.logsTotal && over.logsTotal > 0, JSON.stringify(over));
  assert(
    over.logs.some((l) => l.message.includes("built by the driver")),
    JSON.stringify(over),
  );
  assert(over.artifact.buildId === "bdriven" && over.artifact.nodeId === "n1", "no artifact");
  const later = await expect(200, n1, "GET", `/builds/bdriven?logsOffset=${over.logsTotal - 1}`);
  assert(later.logs.length === 1, JSON.stringify(later));

  const manifest = await expect(200, n1, "GET", "/artifacts/bdriven/manifest");
  assert(manifest.info.memoryMb === 128 && manifest.files.length > 0, JSON.stringify(manifest));
  for (const file of manifest.files) {
    const got = await bytes(n1, `/artifacts/bdriven/files/${file.path}?sparse=true`);
    assert(got.status === 200, `${file.path}: ${got.status}`);
    checkFile(file, got.body);
  }
  const file = manifest.files.find((f) => f.size > 4);
  const whole = await bytes(n1, `/artifacts/bdriven/files/${file.path}`);
  assert(whole.body.length === file.size, `${whole.body.length} of ${file.size}`);
  const part = await bytes(n1, `/artifacts/bdriven/files/${file.path}`, { Range: "bytes=1-3" });
  assert(part.status === 206 && part.body.equals(whole.body.subarray(1, 4)), `${part.status}`);
  await expect(202, n2, "POST", "/artifacts/bdriven/prefetch", { sources: [] });
  await until("n2 has the image", () => existsSync(`${n2.home}/images/tdriven`));
  await expect(204, n1, "DELETE", "/artifacts/bdriven");
  assert(!existsSync(`${n1.home}/images/tdriven`), "the image is still there");
  await expect(404, n1, "GET", "/artifacts/bdriven/manifest");

  await expect(202, n1, "POST", "/builds", {
    buildId: "bstopped",
    templateId: "tstopped",
    from: { kind: "image", image: "base" },
    steps: [{ type: "RUN", args: ["sleep 30"] }],
  });
  await expect(204, n1, "DELETE", "/builds/bstopped");
  const stopped = await expect(200, n1, "GET", "/builds/bstopped");
  assert(stopped.status === "cancelled", JSON.stringify(stopped));

  await expect(204, n1, "POST", "/volumes/vdriven");
  const content = "/volumes/vdriven/content";
  const wrote = await nodeApi(n1, "PUT", `${content}/file?path=/said.txt`, "in the volume");
  assert(wrote.status === 201, wrote.text);
  assert(
    (await bytes(n1, `${content}/file?path=/said.txt`)).body.toString() === "in the volume",
    "",
  );
  const listed = await expect(200, n1, "GET", `${content}/dir?path=/`);
  assert(
    listed.some((e) => e.name === "said.txt"),
    JSON.stringify(listed),
  );
  await expect(204, n1, "DELETE", "/volumes/vdriven");
  await expect(404, n1, "GET", `${content}/dir?path=/`);
});

await step("one broken link does not make a member dead", async () => {
  await ready(n1);
  const lead = nodes.get(await leaderSeenBy(n1));
  const [apart] = others(lead);
  // The sandbox stays: its node is not given up.
  const id = await newSandbox(apart);
  const rules = [
    [lead.udp, apart.udp],
    [apart.udp, lead.udp],
  ].map(([from, to]) => [
    "INPUT",
    "-p",
    "udp",
    "--sport",
    String(from),
    "--dport",
    String(to),
    "-j",
    "DROP",
  ]);
  for (const rule of rules) execFileSync("iptables", ["-I", ...rule]);
  try {
    // Longer than it takes to suspect and then give up a member.
    const third = others(lead, apart)[0];
    const end = Date.now() + 12_000;
    while (Date.now() < end) {
      // The one cut off from the leader cannot read the store; the others say.
      for (const [here, there] of [
        [lead, apart],
        [third, apart],
        [third, lead],
      ]) {
        const told = await call(here, "GET", "/nodes", admin);
        assert(Array.isArray(told.json), `${here.name}: ${told.status} ${told.text}`);
        const seen = told.json.find((m) => m.nodeID === there.name)?.status;
        assert(seen === "ready", `${here.name} sees ${there.name} as ${seen}`);
      }
      await pause(500);
    }
    assert((await call(lead, "GET", `/sandboxes/${id}`)).status !== 404, "it was given up");
  } finally {
    for (const rule of rules) execFileSync("iptables", ["-D", ...rule]);
  }
  await ready(n1);
  assert((await call(n1, "DELETE", `/sandboxes/${id}`)).status === 204, "not removed");
});

await step("no more than two sandboxes move off one node at a time", async () => {
  await ready(n1);
  const [from, ...rest] = [n2, n1, n3];
  const ids = [];
  await status([...rest, n4], "draining");
  for (let i = 0; i < 5; i++) ids.push(await newSandbox(n1));
  await status([...rest, n4], "ready");
  for (const id of ids) {
    execFileSync("dd", [
      "if=/dev/urandom",
      `of=${from.home}/machines/${id}/ballast`,
      "bs=1M",
      "count=150",
    ]);
  }
  await status([from], "draining");
  let most = 0;
  await until(
    "all have left",
    () => {
      const coming = [n1, n3].flatMap((one) =>
        readdirSync(`${one.home}/machines`).filter((e) => e.startsWith(".incoming-")),
      );
      most = Math.max(most, coming.length);
      return ids.every((id) => !existsSync(`${from.home}/machines/${id}`));
    },
    90_000,
  );
  assert(most === 2, `${most} moved at once`);
  await status([from], "ready");
  for (const id of ids) {
    assert((await call(n1, "DELETE", `/sandboxes/${id}`)).status === 204, "not removed");
  }
});

await step("after all have stopped, the store and the cluster are read from disk", async () => {
  const id = (await members(n1))[0].clusterID;
  for (const one of nodes.values()) kill(one);
  await pause(1_000);
  for (const one of nodes.values()) start(one);
  await until(
    "the old value",
    async () => (await resp(n3, [["GET", "apart"]]))[0] === "majority",
    30_000,
  );
  assert((await resp(n2, [["GET", "c"]]))[0] === "from the node", "an early write is lost");
  const all = await until("all ready", async () => {
    const m = await members(n2);
    return m?.length === 4 && m.every((x) => x.status === "ready") && m;
  });
  assert(
    all.every((m) => m.clusterID === id),
    "it was bootstrapped again",
  );
});

for (const one of nodes.values()) if (one.process) kill(one);
try {
  execFileSync("pkill", ["-9", "-x", "microvm"]);
} catch {}
try {
  execFileSync("pkill", ["-9", "-x", "guest"]);
} catch {}
done();
