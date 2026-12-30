// The mesh: machines that meet at a relay. Each "machine" is a state folder
// and a checkouts folder of its own, with its own agent and `sshd`. Build first:
//   blood build -o checkout && node --test mesh.test.mjs
import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { existsSync, lstatSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { userInfo } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { BIN, lab, slam, mountTable } from "./lab.mjs";

const freePort = () =>
  new Promise((done) => {
    const s = createServer().listen(0, "127.0.0.1", () => {
      const { port } = s.address();
      s.close(() => done(port));
    });
  });

/** Starts a relay and gives its address once it listens. */
async function relay(l, listen) {
  const child = spawn(BIN, ["mesh", "relay", "--listen", listen], {
    env: l.env,
    stdio: ["ignore", "ignore", "pipe"],
  });
  l.cleanup.push(() => child.kill());
  let said = "";
  await new Promise((done, failed) => {
    child.stderr.on("data", (d) => (said += d).includes("relaying") && done());
    child.on("exit", (code) => failed(new Error(`relay ended with ${code}: ${said}`)));
  });
  return child;
}

/** A machine of its own; `wrap` is what runs a command on it. */
function machine(l, name, wrap = []) {
  const dir = join(l.root, name);
  const env = {
    CHECKOUTS_DIR: join(dir, "work"),
    CHECKOUTS_STATE: join(dir, "state"),
    HOSTNAME: name,
  };
  const run = (args, cwd = l.src) => {
    const vars = Object.entries(env).map(([k, v]) => `${k}=${v}`);
    const [cmd, ...rest] = [...wrap, "env", ...vars, BIN, ...args];
    return spawnSync(cmd, rest, { cwd, encoding: "utf8", env: l.env, timeout: 30_000 });
  };
  const m = {
    name,
    env,
    work: (p) => join(dir, "work", p),
    run,
    ok: (...a) => {
      const r = run(a);
      assert.equal(r.status, 0, `${name}: ${a.join(" ")}: ${r.stderr}`);
      return r.stdout.trimEnd();
    },
  };
  mkdirSync(dir, { recursive: true });
  l.cleanup.push(() => {
    run(["serve", "stop"]);
    run(["mesh", "down"]);
  });
  return m;
}

const settle = async (done, what) => {
  for (let i = 0; i < 100 && !done(); i++) await new Promise((r) => setTimeout(r, 100));
  assert.ok(done(), what);
};

const members = (m) => JSON.parse(m.ok("--json", "mesh", "ls")).members;

test("a client that leaves at once ends neither the relay nor a member's agent", async (t) => {
  const l = lab(t, { a: "hello\n" });
  const port = await freePort();
  const at = `127.0.0.1:${port}`;
  const child = await relay(l, at);
  const [ann, bob] = ["ann", "bob"].map((n) => machine(l, n));
  const token = ann.ok("mesh", "setup", "--relay", at);
  await slam({ port, host: "127.0.0.1" });
  await slam({ path: join(ann.env.CHECKOUTS_STATE, "mesh", "sock") });
  assert.equal(child.exitCode, null);
  assert.equal(bob.ok("mesh", "join", token), "joined as bob");
});

test("machines join through a relay, see each other, and a token works once", async (t) => {
  const l = lab(t, { a: "hello\n" });
  const at = `127.0.0.1:${await freePort()}`;
  await relay(l, at);
  const [ann, bob, eve] = ["ann", "bob", "eve"].map((n) => machine(l, n));
  assert.equal(bob.run(["mesh", "ls"]).status, 1);
  const token = ann.ok("mesh", "setup", "--relay", at);
  assert.equal(bob.ok("mesh", "join", token), "joined as bob");
  const again = eve.run(["mesh", "join", token]);
  assert.equal(again.status, 1, again.stderr);
  assert.ok(!existsSync(join(l.root, "eve/state/mesh")), "a refused join leaves nothing");

  // One refused at the door does not shut it for others.
  eve.ok("mesh", "join", ann.ok("mesh", "setup"));
  await settle(() => members(bob).length === 3, "bob never heard of eve");
  assert.deepEqual(
    members(bob).map((m) => [m.name, m.online, m.this, m.founder]),
    [
      ["ann", true, false, true],
      ["bob", true, true, false],
      ["eve", true, false, false],
    ],
  );
  // Members reach each other, not only the one that keeps the list.
  eve.ok("new", ".", "--name", "mine", "--copy");
  assert.match(bob.ok("new", "eve:mine"), /mine-1|mine/);

  // Only the one that keeps the list changes it; others ask.
  bob.ok("mesh", "rm", "eve");
  assert.deepEqual(
    members(ann).map((m) => m.name),
    ["ann", "bob"],
  );
  await settle(
    () => !existsSync(join(l.root, "eve/state/mesh")),
    `eve was not told: ${existsSync(join(l.root, "eve/state/mesh")) && readFileSync(join(l.root, "eve/state/mesh/log"), "utf8").slice(-900)}`,
  );
  assert.equal(eve.run(["mesh", "ls"]).status, 1);
  assert.equal(ann.run(["mesh", "leave"]).status, 1, "others are still in it");
  bob.ok("mesh", "leave");
  assert.deepEqual(
    members(ann).map((m) => m.name),
    ["ann"],
  );
  ann.ok("mesh", "leave");
  assert.ok(!existsSync(join(l.root, "ann/state/mesh")));
});

test("send, pull, push and attach go to a member by its name", async (t) => {
  const l = lab(t, { a: "one\n" });
  const at = `127.0.0.1:${await freePort()}`;
  const first = await relay(l, at);
  const [ann, bob] = ["ann", "bob"].map((n) => machine(l, n));
  bob.ok("mesh", "join", ann.ok("mesh", "setup", "--relay", at));

  ann.ok("new", ".", "--name", "c");
  const there = join(l.root, "bob/sent");
  ann.ok("send", "c", `bob:${there}`);
  // A linked checkout there, through real ssh: the path is a link to a mount.
  assert.ok(lstatSync(there).isSymbolicLink(), "the files were copied");
  assert.equal(readFileSync(join(there, "a"), "utf8"), "one\n");
  writeFileSync(join(there, "new"), "from bob\n");
  ann.ok("pull", "c");
  assert.equal(readFileSync(join(ann.work("c"), "new"), "utf8"), "from bob\n");
  writeFileSync(join(ann.work("c"), "a"), "two\n");
  ann.ok("push", "c");
  assert.equal(readFileSync(join(there, "a"), "utf8"), "two\n");
  // A large file comes through whole.
  const big = Buffer.alloc(5_000_000, "0123456789abcdef");
  writeFileSync(join(ann.work("c"), "big"), big);
  ann.ok("push", "c");
  assert.ok(readFileSync(join(there, "big")).equals(big));

  // A relay that stopped and started again is found again.
  const stopped = new Promise((done) => first.on("exit", done));
  first.kill();
  await stopped;
  await relay(l, at);
  await settle(() => members(ann).every((m) => m.online), "not back at the relay");
  ann.ok("push", "c");

  // `down` leaves this machine out of reach, and `up` brings it back.
  bob.ok("mesh", "down");
  assert.equal(ann.run(["push", "c"]).status === 0, false);
  bob.ok("mesh", "up");
  await settle(() => members(ann).every((m) => m.online), "bob did not come back");

  // `attach --lazy` mounts it there through the same way.
  const seen = join(l.root, "bob/seen");
  const child = spawn(BIN, ["attach", "c", "--to", `bob:${seen}`, "--lazy"], {
    env: { ...l.env, ...ann.env },
    stdio: ["pipe", "pipe", "pipe"],
  });
  l.cleanup.push(() => child.kill());
  let said = "";
  child.stderr.on("data", (d) => (said += d));
  const ended = new Promise((done) => child.on("exit", done));
  await new Promise((done, failed) => {
    child.stdout.on("data", (d) => String(d).includes("mounted") && done());
    child.on("exit", (code) => failed(new Error(`ended with ${code}: ${said}`)));
  });
  assert.equal(readFileSync(join(seen, "a"), "utf8"), "two\n");
  writeFileSync(join(seen, "a"), "three\n");
  // Ann's own mount of the checkout may hold on to the old text for 5 seconds.
  const own = () => readFileSync(join(ann.work("c"), "a"), "utf8");
  for (let i = 0; i < 150 && own() !== "three\n"; i++) await new Promise((r) => setTimeout(r, 100));
  assert.equal(own(), "three\n");
  child.stdin.end();
  assert.equal(await ended, 0, said);
  assert.ok(!mountTable().includes(seen));
});

test("members with an address need no relay, and use it first where there is one", async (t) => {
  const l = lab(t, { a: "one\n" });
  const address = async () => `127.0.0.1:${await freePort()}`;

  // No relay at all.
  const [ann, bob, cat] = ["ann", "bob", "cat"].map((n) => machine(l, n));
  assert.match(ann.run(["mesh", "setup", "--relay", "off"]).stderr, /--direct/);
  const token = ann.ok("mesh", "setup", "--relay", "off", "--direct", await address());
  assert.match(bob.run(["mesh", "join", token]).stderr, /--direct/);
  bob.ok("mesh", "join", token, "--direct", await address());
  cat.ok("mesh", "join", ann.ok("mesh", "setup"), "--direct", await address());
  await settle(() => members(bob).length === 3, "bob never heard of cat");
  assert.ok(
    members(bob).every((m) => m.online),
    JSON.stringify(members(bob)),
  );
  ann.ok("new", ".", "--name", "c", "--copy");
  const there = join(l.root, "bob/sent");
  ann.ok("send", "c", `bob:${there}`);
  assert.equal(readFileSync(join(there, "a"), "utf8"), "one\n");
  bob.ok("mesh", "leave");
  cat.ok("mesh", "leave");
  ann.ok("mesh", "leave");

  // With a relay: it is stopped, and those with an address still reach each
  // other; one whose address does not answer is reached through the relay.
  const at = await address();
  const through = await relay(l, at);
  const [dan, eve, fay] = ["dan", "eve", "fay"].map((n) => machine(l, n));
  const first = dan.ok("mesh", "setup", "--relay", at, "--direct", await address());
  eve.ok("mesh", "join", first, "--direct", await address());
  // Port 1 of the loopback: nothing there.
  fay.ok("mesh", "join", dan.ok("mesh", "setup"), "--direct", "127.0.0.1:1");
  dan.ok("new", ".", "--name", "d", "--copy");
  dan.ok("send", "d", `fay:${join(l.root, "fay/sent")}`);
  const stopped = new Promise((done) => through.on("exit", done));
  through.kill();
  await stopped;
  dan.ok("send", "d", `eve:${join(l.root, "eve/sent")}`);
  assert.equal(readFileSync(join(l.root, "eve/sent/a"), "utf8"), "one\n");
  assert.notEqual(dan.run(["push", "d", "--to", "fay"]).status, 0);
});

/** What runs a command as ourselves in a network of its own. */
const inNetns = (ns) => [
  ..."sudo -n ip netns exec".split(" "),
  ns,
  ..."sudo -n -u".split(" "),
  userInfo().username,
];

// A missing ping must not count as proof that two machines are isolated.
// Check before changing the host's forwarding setting.
function requireNetworkTools(...commands) {
  for (const command of commands) {
    const found = spawnSync("/bin/sh", ["-c", 'command -v "$1"', "check", command], {
      env: { ...process.env, PATH: `${process.env.PATH}:/usr/sbin:/sbin` },
    });
    assert.equal(found.status, 0, `the network namespace test requires ${command}`);
  }
}

const canSplit =
  process.platform === "linux" && spawnSync("sudo", ["-n", "ip", "netns", "list"]).status === 0;

test(
  "two machines that cannot reach each other meet at the relay",
  { skip: !canSplit },
  async (t) => {
    requireNetworkTools("ping");
    const l = lab(t, { a: "far\n" });
    const root = (...a) => execFileSync("sudo", ["-n", ...a], { encoding: "utf8" });
    // Each in a network of its own that can reach the relay's address only:
    // nothing is forwarded between them.
    root("sysctl", "-qw", "net.ipv4.ip_forward=0");
    root("ip", "addr", "add", "10.201.0.1/32", "dev", "lo");
    l.cleanup.push(() => root("ip", "addr", "del", "10.201.0.1/32", "dev", "lo"));
    const nets = ["ann", "bob"].map((name, i) => {
      const ns = `ck-${name}`;
      root("ip", "netns", "add", ns);
      l.cleanup.push(() => root("ip", "netns", "del", ns));
      root("ip", "link", "add", `v${name}`, "type", "veth", "peer", "name", "eth0", "netns", ns);
      root("ip", "addr", "add", `10.200.${i}.1/24`, "dev", `v${name}`);
      root("ip", "link", "set", `v${name}`, "up");
      root("ip", "-n", ns, "addr", "add", `10.200.${i}.2/24`, "dev", "eth0");
      root("ip", "-n", ns, "link", "set", "eth0", "up");
      root("ip", "-n", ns, "link", "set", "lo", "up");
      root("ip", "-n", ns, "route", "add", "default", "via", `10.200.${i}.1`);
      return ns;
    });
    const reach = spawnSync("sudo", [
      "-n",
      "ip",
      "netns",
      "exec",
      nets[0],
      "ping",
      "-c1",
      "-W1",
      "10.200.1.2",
    ]);
    assert.equal(reach.status, 1, `expected no ping reply: ${reach.stderr}`);
    const at = "10.201.0.1:4400";
    await relay(l, at);
    const [ann, bob] = ["ann", "bob"].map((name, i) => machine(l, name, inNetns(nets[i])));
    bob.ok("mesh", "join", ann.ok("mesh", "setup", "--relay", at));
    ann.ok("new", ".", "--name", "c", "--copy");
    const there = join(l.root, "bob/sent");
    // Each `ip netns exec` has mounts of its own, which we could not look into.
    ann.ok("send", "c", `bob:${there}`, "--copy");
    assert.equal(readFileSync(join(there, "a"), "utf8"), "far\n");
    // Nothing gets from one to the other here, so it all goes by the relay.
    const log = readFileSync(join(l.root, "ann/state/mesh/log"), "utf8");
    assert.match(log, /reaching bob through the relay/);
    writeFileSync(join(there, "a"), "changed there\n");
    ann.ok("pull", "c");
    assert.equal(readFileSync(join(ann.work("c"), "a"), "utf8"), "changed there\n");
  },
);

test(
  "behind two routers that rewrite addresses, members reach each other directly",
  {
    skip: !canSplit,
  },
  async (t) => {
    requireNetworkTools("iptables", "ping");
    const l = lab(t, { a: "punched\n" });
    const root = (...a) => execFileSync("sudo", ["-n", ...a], { encoding: "utf8" });
    root("sysctl", "-qw", "net.ipv4.ip_forward=1");
    l.cleanup.push(() => root("sysctl", "-qw", "net.ipv4.ip_forward=0"));
    root("ip", "addr", "add", "10.201.0.1/32", "dev", "lo");
    l.cleanup.push(() => root("ip", "addr", "del", "10.201.0.1/32", "dev", "lo"));
    const netns = (name) => {
      root("ip", "netns", "add", name);
      l.cleanup.push(() => root("ip", "netns", "del", name));
      root("ip", "-n", name, "link", "set", "lo", "up");
    };
    const address = (ns, dev, at) => {
      const where = ns ? ["-n", ns] : [];
      root("ip", ...where, "addr", "add", at, "dev", dev);
      root("ip", ...where, "link", "set", dev, "up");
    };
    // Each machine sits behind a router of its own, as at home: the router
    // rewrites what goes out and drops what nobody inside asked for.
    const nets = ["ann", "bob"].map((name, i) => {
      const ns = `ck-${name}`;
      const router = `ck-${name}-r`;
      netns(ns);
      netns(router);
      root("ip", "link", "add", `w${name}`, "type", "veth", "peer", "name", "wan", "netns", router);
      root(
        "ip",
        "-n",
        router,
        "link",
        "add",
        "lan",
        "type",
        "veth",
        "peer",
        "name",
        "eth0",
        "netns",
        ns,
      );
      address(null, `w${name}`, `10.210.${i}.1/24`);
      address(router, "wan", `10.210.${i}.2/24`);
      address(router, "lan", `10.220.${i}.1/24`);
      address(ns, "eth0", `10.220.${i}.2/24`);
      root("ip", "-n", router, "route", "add", "default", "via", `10.210.${i}.1`);
      root("ip", "-n", ns, "route", "add", "default", "via", `10.220.${i}.1`);
      const inside = (...a) => root("ip", "netns", "exec", router, ...a);
      inside("sysctl", "-qw", "net.ipv4.ip_forward=1");
      inside("iptables", "-t", "nat", "-A", "POSTROUTING", "-o", "wan", "-j", "MASQUERADE");
      inside("iptables", "-A", "INPUT", "-i", "wan", "-j", "DROP");
      return ns;
    });
    // The machine of one is not an address the other can name.
    const reach = spawnSync("sudo", [
      ..."-n ip netns exec".split(" "),
      nets[0],
      ..."ping -c1 -W1 10.220.1.2".split(" "),
    ]);
    assert.equal(reach.status, 1, `expected no ping reply: ${reach.stderr}`);
    const at = "10.201.0.1:4400";
    await relay(l, at);
    const [ann, bob] = ["ann", "bob"].map((name, i) => machine(l, name, inNetns(nets[i])));
    bob.ok("mesh", "join", ann.ok("mesh", "setup", "--relay", at));
    ann.ok("new", ".", "--name", "c", "--copy");
    const there = join(l.root, "bob/sent");
    ann.ok("send", "c", `bob:${there}`, "--copy");
    assert.equal(readFileSync(join(there, "a"), "utf8"), "punched\n");
    assert.match(readFileSync(join(l.root, "ann/state/mesh/log"), "utf8"), /reached bob directly/);
  },
);
