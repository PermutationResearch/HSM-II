// Several `microvm serve` processes as one cluster, on this host: each has a
// folder, an HTTP port and a member port of its own. Run by cluster.sh.
import { execFileSync, spawn } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import {
  existsSync,
  mkdirSync,
  openSync,
  readdirSync,
  readFileSync,
  statSync,
  writeFileSync,
} from "node:fs";
import net from "node:net";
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
  one.process = spawn(
    bin,
    [
      "serve",
      `--port=${one.http}`,
      `--cluster-listen=127.0.0.1:${one.udp}`,
      `--cluster-advertise=${advertise}`,
      "--join=127.0.0.1:7101,127.0.0.1:7102,127.0.0.1:7103",
      `--cluster-secret-file=${root}/${one.secretFile}`,
      `--node-id=${one.name}`,
      `--resp-listen=127.0.0.1:${one.resp}`,
      "--bootstrap-expect=3",
      ...one.more,
    ],
    { env: { ...process.env, MICROVM_HOME: one.home }, stdio: ["ignore", log, log] },
  );
}

function kill(one) {
  one.process.kill("SIGKILL");
  one.process = null;
}

const keyOf = (file) => readFileSync(`${root}/n1/${file}`, "utf8").trim();
let user, admin;

async function call(one, method, path, headers = user, body) {
  const r = await fetch(`http://127.0.0.1:${one.http}${path}`, {
    method,
    headers,
    body: body === undefined || typeof body === "string" ? body : JSON.stringify(body),
    signal: AbortSignal.timeout(20_000),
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
    if (all.includes(id)) return nodes.get(m.nodeID);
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
  } finally {
    for (const rule of rules) execFileSync("iptables", ["-D", ...rule]);
  }
  await until(
    "it is back",
    async () => (await resp(cut, [["GET", "apart"]]))[0] === "majority",
    30_000,
  );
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
