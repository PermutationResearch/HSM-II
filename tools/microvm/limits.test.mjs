// What a machine may do besides running: a lifetime, tags, copies, numbers,
// events, webhooks and volumes. Starts real ones; see cli.test.mjs.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { existsSync, readdirSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import test from "node:test";
import { box, until } from "./box.mjs";

const states = (b) => Object.fromEntries(b.list().map((m) => [m.name, m.state]));
const kinds = (b, name) =>
  JSON.parse(b.ok("events", name, "--json")).map((e) => e.type.split(".").at(-1));

test("a machine ends when its lifetime is over, or is paused, and that can be changed", async (t) => {
  const b = box(t);
  const dir = b.folder("w");
  b.ok("start", "short", "--dir", dir, "--seconds", "2");
  b.ok("start", "nap", "--dir", dir, "--seconds", "2", "--at-end", "pause");
  b.ok("start", "long", "--dir", dir, "--minutes", "1");
  b.ok("timeout", "long", "--seconds", "0");
  assert.equal(b.list().find((m) => m.name === "long").ends, 0);
  await until(() => !("short" in states(b)) && states(b).nap === "paused");
  assert.equal(states(b).long, "running");
  // Going on gives it as long again.
  assert.equal(b.probe("nap", "words", "back"), "back\n");
  await until(() => states(b).nap === "paused");
  b.ok("timeout", "long", "--seconds", "1");
  await until(() => !("long" in states(b)));
  assert.deepEqual(kinds(b, "short"), ["created", "killed"]);
  assert.equal(JSON.parse(b.ok("events", "short", "--json")).at(-1).reason, "timeout");
  assert.deepEqual(kinds(b, "nap").slice(0, 4), ["created", "paused", "resumed", "paused"]);
});

test("tags filter the list, and several alike start at once or not at all", (t) => {
  const b = box(t);
  b.ok("start", "n", "--dir", b.folder("w"), "--count", "3", "--tag", "team=red", "--tag", "x=1");
  b.ok("start", "other", "--dir", b.folder("v"), "--tag", "team=blue");
  const names = (...args) => b.list(...args).map((m) => m.name);
  assert.deepEqual(names("--tag", "team=red"), ["n-1", "n-2", "n-3"]);
  assert.deepEqual(names("--tag", "team=red", "--tag", "x=2"), []);
  b.ok("pause", "other");
  assert.deepEqual(names("--state", "paused"), ["other"]);
  assert.match(b.vm("start", "bad", "--tag", "nothing").err, /KEY=VALUE/);
  // The second name is taken, so the first one goes again.
  b.ok("start", "m-2", "--dir", b.folder("u"));
  assert.match(b.vm("start", "m", "--dir", b.folder("z"), "--count", "2").err, /m-2 already/);
  assert.ok(!("m-1" in states(b)));
});

test("copies of a running machine go their own way, and it says what it uses", (t) => {
  const b = box(t);
  const memory = 384;
  b.ok("start", "one", "--dir", b.folder("w"), "--memory", String(memory));
  b.probe("one", "write", "/tmp/kept");
  b.ok("fork", "one", "--as", "two", "--count", "2");
  for (const n of ["two-1", "two-2"])
    assert.equal(b.probe(n, "read", "/tmp/kept"), "from the guest\n");
  assert.deepEqual(
    b.list().filter((m) => m.state === "snapshot"),
    [],
  );
  const m = JSON.parse(b.ok("metrics", "one", "--json"));
  const seen = JSON.stringify(m);
  assert.equal(m.cpuCount, 2, seen);
  // The kernel keeps a part of what was asked for to itself.
  assert.ok(m.memTotal > (memory * 0.75) << 20 && m.memTotal <= memory << 20, seen);
  assert.ok(m.memUsed > 0 && m.memUsed < m.memTotal, seen);
  assert.ok(m.diskTotal > 0 && m.cpuUsedPct >= 0 && m.cpuUsedPct <= 100, seen);
  b.ok("pause", "one");
  assert.match(b.vm("metrics", "one").err, /does not run/);
  assert.equal(states(b).one, "paused");
});

test("a webhook is told of events, signed with its secret", async (t) => {
  const b = box(t);
  const got = [];
  const server = createServer((req, res) => {
    let body = "";
    req.on("data", (d) => (body += d));
    req.on("end", () => {
      got.push({ headers: req.headers, body });
      res.writeHead(204).end();
    });
  });
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  t.after(() => server.close());
  const url = `http://127.0.0.1:${server.address().port}/hook`;
  const id = b
    .ok("webhook", "add", url, "--secret", "s3", "--event", "sandbox.lifecycle.killed")
    .trim();
  assert.match(b.ok("webhook", "list"), new RegExp(id));
  b.ok("start", "one", "--dir", b.folder("w"));
  b.ok("stop", "one");
  await until(() => got.length);
  await new Promise((done) => setTimeout(done, 500));
  assert.equal(got.length, 1);
  const { headers, body } = got[0];
  assert.equal(JSON.parse(body).type, "sandbox.lifecycle.killed");
  assert.equal(JSON.parse(body).sandboxId, "one");
  assert.equal(JSON.parse(body).eventLabel, "kill");
  assert.equal(JSON.parse(body).eventData.kill_reason, "request");
  assert.equal(JSON.parse(body).event_data.kill_reason, "request");
  const expected = createHash("sha256")
    .update("s3" + body)
    .digest("base64")
    .replace(/=+$/, "");
  assert.equal(headers["e2b-signature"], expected);
  assert.equal(headers["e2b-webhook-id"], id);
  b.ok("webhook", "remove", id);
  assert.equal(b.ok("webhook", "list"), "");
});

test("a volume keeps its files for the next machine", (t) => {
  const b = box(t);
  b.ok("volume", "create", "data");
  b.ok("start", "one", "--dir", b.folder("w"), "--volume", "data:/data");
  b.probe("one", "write", "/data/kept");
  assert.match(b.vm("volume", "remove", "data").err, /one has the volume/);
  b.ok("stop", "one");
  // Its folder is named by its ID.
  const volumes = join(b.home, "volumes");
  assert.ok(readdirSync(volumes).some((id) => existsSync(join(volumes, id, "kept"))));
  b.ok("start", "two", "--dir", b.folder("v"), "--volume", "data:/mnt:ro");
  assert.equal(b.probe("two", "read", "/mnt/kept"), "from the guest\n");
  assert.equal(b.vm("exec", "two", "--", "/work/probe", "write", "/mnt/more").code, 1);
  b.ok("stop", "two");
  assert.equal(b.ok("volume", "list"), "data\n");
  b.ok("volume", "remove", "data");
  assert.equal(b.ok("volume", "list"), "");
});
