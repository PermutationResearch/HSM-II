// The server, asked as E2B's own programs ask it. The official SDK is not on
// this computer, so these are plain requests in its documented shapes.
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { createHash, createHmac, hkdfSync } from "node:crypto";
import { existsSync, mkdirSync, statSync, symlinkSync, readFileSync, writeFileSync } from "node:fs";
import { createServer, request } from "node:http";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, box, image, server, until } from "./box.mjs";

const skip = !existsSync("/opt/homebrew/opt/e2fsprogs/sbin/mke2fs") && "needs mke2fs";

/** A request with headers that fetch does not let a program set. */
const bare = (port, path, headers) =>
  new Promise((done, fail) => {
    const r = request({ host: "127.0.0.1", port, path, headers }, (a) => {
      a.resume();
      done(a.statusCode);
    });
    r.on("error", fail);
    r.end();
  });

test("only a caller with the key, and no web page from elsewhere, gets an answer", async (t) => {
  const b = box(t);
  const s = await server(b);
  assert.equal(statSync(join(b.home, "key")).mode & 0o777, 0o600);
  assert.match(s.key, /^e2b_[0-9a-f]{40}$/);
  assert.doesNotMatch(s.log(), new RegExp(s.key));

  assert.equal((await fetch(`${s.base}/sandboxes`)).status, 401);
  const wrong = await fetch(`${s.base}/sandboxes`, { headers: { "X-API-KEY": `${s.key}x` } });
  assert.equal(wrong.status, 401);
  assert.equal((await wrong.json()).code, 401);
  assert.deepEqual(await s.want(200, "GET", "/sandboxes"), []);

  const key = { "x-api-key": s.key };
  assert.equal(await bare(s.port, "/sandboxes", { ...key, host: `evil.test:${s.port}` }), 403);
  assert.equal(await bare(s.port, "/sandboxes", { ...key, origin: "http://evil.test" }), 403);
  assert.equal(await bare(s.port, "/sandboxes", { ...key, origin: "null" }), 403);
  assert.equal(
    await bare(s.port, "/sandboxes", { ...key, origin: `http://127.0.0.1:${s.port}` }),
    200,
  );
  assert.equal(
    await bare(s.port, "/sandboxes", { ...key, "x-pad": "a".repeat(40_000) }).catch(() => 0),
    0,
  );
  await s.want(413, "POST", "/sandboxes", "x".repeat(2_000_000)).catch(() => {});
  await s.want(404, "GET", "/nothing");
  await s.want(400, "POST", "/sandboxes", "{not json");

  const made = await s.want(201, "POST", "/api-keys", { name: "ci" });
  assert.match(made.key, /^e2b_[0-9a-f]{40}$/);
  await s.want(200, "GET", "/sandboxes", undefined, { "X-API-KEY": made.key });
  const listed = await s.want(200, "GET", "/api-keys");
  assert.deepEqual([listed.length, listed[0].name, listed[0].key], [1, "ci", undefined]);
  await s.want(200, "PATCH", `/api-keys/${made.id}`, { name: "ci2" });
  await s.want(204, "DELETE", `/api-keys/${made.id}`);
  await s.want(401, "GET", "/sandboxes", undefined, { "X-API-KEY": made.key });
});

test("serve settings apply VMON public URLs to signed uploads and validate the exact origin", async (t) => {
  const b = box(t);
  b.env.VMON_PUBLIC_URL = "https://api.example.test/prefix/";
  b.env.VMON_MAX_VCPUS = "9";
  b.env.VMON_MAX_MEMORY_MB = "2048";
  const s = await server(b);
  const { templateID } = await s.want(202, "POST", "/v3/templates", { name: "public" });
  const hash = "ab".repeat(32);
  const { url } = await s.want(201, "GET", `/templates/public/files/${hash}`);
  const target = new URL(url);
  assert.equal(target.origin, "https://api.example.test");
  assert.equal(target.pathname, `/prefix/templates/${templateID}/files/${hash}/upload`);
  assert.ok(target.searchParams.has("signature"));
  const headers = { "X-API-KEY": s.key, host: target.host };
  assert.equal(await bare(s.port, "/sandboxes", { ...headers, origin: target.origin }), 200);
  assert.equal(
    await bare(s.port, "/sandboxes", { ...headers, origin: "https://other.example.test" }),
    403,
  );
  const [node] = await s.want(200, "GET", "/nodes", undefined, s.admin);
  assert.equal(node.metrics.cpuCount, 9);
  assert.equal(node.metrics.memoryTotalBytes, 2048 * 1024 * 1024);
});

test("serve settings prefer flags over both environment names and pass them to workers", async (t) => {
  const b = box(t);
  b.env.MICROVM_PORT = "invalid";
  b.env.MICROVM_PUBLIC_URL = "invalid";
  b.env.MICROVM_CLUSTER_CPUS = "4";
  b.env.VMON_MAX_VCPUS = "7";
  b.env.VMON_MAX_MEMORY_MB = "1234";
  b.env.MICROVM_NET = "tap";
  b.env.VMON_EGRESS_INTERNAL_ALLOW = "invalid";
  const volumeDir = join(b.top, "shared");
  const s = await server(b, [
    "--listen",
    "127.0.0.1:0",
    "--home",
    b.home,
    "--net",
    "user",
    "--hugepage-pool-mb",
    "0",
    "--max-vcpus",
    "6",
    "--max-memory-mb",
    "3072",
    "--public-url",
    "https://proxy.example.test/",
    "--volumes-dir",
    volumeDir,
    "--egress-internal-allow",
    "10.9.0.0/16,fd00::/8",
    "--step-cache-mb",
    "8",
  ]);
  const cluster = await s.want(200, "GET", "/admin/cluster", undefined, s.admin);
  assert.equal(cluster.members[0].node.cpus, 6);
  assert.equal(cluster.members[0].node.memoryMB, 3072);
  const volume = await s.want(201, "POST", "/volumes", { name: "fixture" });
  assert.ok(statSync(join(volumeDir, "local", volume.volumeID)).isDirectory());
  mkdirSync(join(volumeDir, "other-team"));
  const volumes = await s.want(200, "GET", "/volumes");
  assert.deepEqual(
    volumes.map((item) => item.volumeID),
    [volume.volumeID],
  );
  await s.want(409, "POST", "/volumes", { name: "fixture" });
  await s.want(202, "POST", "/v3/templates", { name: "config" });
  const { url } = await s.want(201, "GET", `/templates/config/files/${"cd".repeat(32)}`);
  assert.equal(new URL(url).origin, "https://proxy.example.test");
});

test("serve settings recognize --data-dir and reject incompatible gossip settings", async (t) => {
  const b = box(t);
  const bad = spawnSync(BIN, ["serve", "--cluster-listen", "127.0.0.1:7101"], {
    env: { ...b.env, VMON_GOSSIP_LISTEN: "0.0.0.0:7201" },
    encoding: "utf8",
    timeout: 5000,
  });
  assert.equal(bad.status, 125, bad.stderr);
  assert.match(bad.stderr, /same IP/);
  const s = await server(b, ["--port", "0", "--data-dir", b.home]);
  await s.want(200, "GET", "/sandboxes");
});

test("serve settings reject invalid ports, unsafe base URLs and unsupported host settings", (t) => {
  const b = box(t);
  for (const [flag, value, expected] of [
    ["--listen", "127.0.0.1:65536", /65535/],
    ["--public-url", "https://name:password@example.test/", /HTTP/],
    ["--public-url", "https://example.test/?query", /HTTP/],
    ["--agent", join(b.top, "missing"), /cannot be read/],
    ["--net", "tap", /Linux host/],
    ["--net-pool", "172.20.0.0/16", /Linux TAP/],
    ["--gpu-driver", "/unavailable", /NVIDIA GPU/],
    ["--vmm-user", "1001:1001", /drop a machine/],
    ["--gossip-listen", "127.0.0.1:7201", /requires --cluster-listen/],
    ["--join", "127.0.0.1:7202", /require --cluster-listen/],
    ["--node-id", "standalone", /require --cluster-listen/],
    ["--hugepage-pool-mb", "1", /no pool/],
    ["--step-cache-mb", "lots", /number/],
    ["--lazy-resume", "maybe", /true or false/],
    ["--egress-internal-allow", "10.9.0.0/16,10.1.0.0/33", /invalid internal CIDR/],
    ["--egress-internal-allow", "fe80::/129", /invalid internal CIDR/],
  ]) {
    const result = spawnSync(BIN, ["serve", flag, value], {
      env: b.env,
      encoding: "utf8",
      timeout: 5000,
    });
    assert.equal(result.status, 125, flag + " " + result.stderr);
    assert.match(result.stderr, expected);
    assert.doesNotMatch(result.stderr, /name:password/);
  }
});

test("signed uploads bind the template, archive and expiry without a client key", async (t) => {
  const s = await server(box(t));
  const make = (name) => s.want(202, "POST", "/v3/templates", { name });
  const { templateID: id } = await make("source");
  const { templateID: other, buildID } = await make("other");
  const hash = "ab".repeat(32);
  const file = (name) => s.want(201, "GET", `/templates/${name}/files/${hash}`);
  const { url } = await file("source");
  const target = new URL(url);
  assert.equal(target.pathname, `/templates/${id}/files/${hash}/upload`);
  assert.ok(target.searchParams.has("signature"));
  const put = async (address) =>
    (await fetch(address, { method: "PUT", body: Buffer.alloc(1024) })).status;
  assert.equal(await put(url.replace(id, other)), 403);
  assert.equal(await put(url.replace(hash, "cd".repeat(32))), 403);
  assert.equal(await put(url.replace(/expires=\d+/, "expires=1")), 403);
  assert.equal(await put(url), 200);
  assert.equal((await file(id)).present, true);
  assert.equal((await file(other)).present, false);
  const missing = await s.want(400, "POST", `/v2/templates/${other}/builds/${buildID}`, {
    fromImage: "base",
    steps: [{ type: "COPY", args: ["a", "/b"], filesHash: hash }],
  });
  assert.equal(missing.message, `files for step 1 (${hash}) were not uploaded`);
  await s.want(204, "DELETE", `/templates/${id}`);
  assert.equal(await put(url), 404);
});

test("operator controls local node health and admission across the node and cluster APIs", async (t) => {
  const b = box(t);
  const s = await server(b);
  const read = (path) => s.want(200, "GET", path, undefined, s.admin);
  const set = (status) => s.want(204, "POST", "/nodes/local", { status }, s.admin);
  const check = async (status) => {
    assert.equal((await read("/nodes"))[0].status, status);
    assert.equal((await read("/nodes/local")).status, status);
    assert.equal((await read("/admin/cluster")).members[0].node.status, status);
  };
  await check("ready");
  // An older server left an empty marker when the operator drained the node.
  writeFileSync(join(b.home, "draining"), "");
  await check("draining");
  for (const status of ["unhealthy", "draining"]) {
    await set(status);
    await s.want(401, "POST", "/nodes/local", { status: "ready" });
    await s.want(400, "POST", "/nodes/local", { status: "invalid" }, s.admin);
    await check(status);
    const refused = await s.want(503, "POST", "/sandboxes", { templateID: "none" });
    assert.match(refused.message, new RegExp(status));
  }
  await set("ready");
  await check("ready");
  await s.want(404, "POST", "/sandboxes", { templateID: "none" });
});

test("sandbox logs merge console and agent records before filtering and paging", async (t) => {
  const b = box(t);
  const s = await server(b);
  const dir = join(b.home, "machines", "logsbox");
  mkdirSync(dir, { recursive: true });
  const now = Date.now();
  const old = now - 8 * 86400000;
  const stamp = (ms) => new Date(ms).toISOString();
  writeFileSync(join(dir, "about.json"), "{}");
  writeFileSync(join(dir, "life.json"), JSON.stringify({ started_ms: old }));
  writeFileSync(join(dir, "state"), "");
  const lines = [old, now - 2000].map((time) =>
    JSON.stringify({ timestamp: stamp(time), message: "agent" }),
  );
  writeFileSync(join(dir, "log.jsonl"), lines.join("\n") + "\n");
  const entry = (ts, msg) =>
    "noise vmon-log:" + JSON.stringify({ ts, msg, level: "WARNING", attempt: 2 });
  writeFileSync(
    join(dir, "console.log"),
    [
      "old boot",
      entry(now - 3000, "first"),
      "kernel report",
      entry(now - 1000, "last"),
      "vmon-log:bad",
    ].join("\n"),
  );
  const path = "/sandboxes/logsbox/logs";
  const all = await s.want(200, "GET", path);
  assert.deepEqual(
    all.logEntries.map((l) => l.message),
    ["first", "kernel report", "agent", "last", "vmon-log:bad"],
  );
  assert.equal(all.logEntries[1].timestamp, stamp(now - 3000));
  const newest = await s.want(200, "GET", "/v2" + path + "?level=warn&limit=1");
  assert.equal(newest.logs[0].message, "last");
  assert.equal(newest.logs[0].fields.attempt, "2");
  assert.equal(JSON.parse(all.logs[0].line).attempt, "2");
  const lookup = async (query) =>
    (await s.want(200, "GET", "/v2" + path + query)).logs.map((l) => l.message);
  assert.deepEqual(await lookup("?cursor=0"), []);
  assert.deepEqual(await lookup(`?cursor=${now - 2000}&limit=2`), ["agent", "kernel report"]);
  assert.deepEqual(await lookup(`?cursor=${now - 2000}&direction=forward&limit=2`), [
    "agent",
    "last",
  ]);
  assert.deepEqual(await lookup("?search=kernel%20rep"), ["kernel report"]);
  assert.deepEqual(await lookup("?search=Kernel"), []);
  assert.deepEqual(await lookup("?search=attempt"), []);
  assert.equal((await s.want(200, "GET", "/v2" + path + "?search=boot")).logs.length, 0);
});

test("retired history keeps only logs, metrics and start times and expires after seven days", async (t) => {
  const b = box(t);
  const s = await server(b);
  const now = Date.now();
  const machine = (id) => {
    const dir = join(b.home, "machines", id);
    mkdirSync(dir, { recursive: true });
    writeFileSync(join(dir, "about.json"), "{}");
    writeFileSync(join(dir, "state"), "");
    writeFileSync(
      join(dir, "life.json"),
      JSON.stringify({ started_ms: now, tags: ["private=tag"] }),
    );
    writeFileSync(join(dir, "log.jsonl"), "host log");
    writeFileSync(join(dir, "console.log"), "guest log");
    writeFileSync(join(dir, "metrics.jsonl"), "reading");
    b.ok("stop", id);
    assert.equal(existsSync(dir), false);
    return join(b.home, "history", id);
  };
  const history = machine("finished");
  assert.equal(statSync(history).mode & 0o777, 0o700);
  assert.equal(readFileSync(join(history, "console.log"), "utf8"), "guest log");
  assert.equal(readFileSync(join(history, "log.jsonl"), "utf8"), "host log");
  assert.equal(readFileSync(join(history, "metrics.jsonl"), "utf8"), "reading");
  const life = JSON.parse(readFileSync(join(history, "life.json"), "utf8"));
  assert.equal(life.started_ms, now);
  assert.deepEqual(life.tags, []);
  assert.equal(existsSync(join(history, "about.json")), false);
  await s.want(404, "GET", "/v2/sandboxes/finished/logs");
  writeFileSync(join(b.home, "killed", "finished"), String(Math.floor(now / 1000) - 8 * 86400));
  assert.ok(existsSync(machine("recent")));
  assert.equal(existsSync(history), false);
});

test("lifecycle reads keep the API shape while signed webhooks include the driver fields", async (t) => {
  const b = box(t);
  const s = await server(b);
  let received;
  const receiver = createServer((request, response) => {
    let body = "";
    request.setEncoding("utf8");
    request.on("data", (chunk) => {
      body += chunk;
    });
    request.on("end", () => {
      received = { body, headers: request.headers };
      response.writeHead(204).end();
    });
  });
  await new Promise((done) => receiver.listen(0, "127.0.0.1", done));
  t.after(() => receiver.close());
  const url = `http://127.0.0.1:${receiver.address().port}/hook`;
  b.ok("webhook", "add", url, "--secret", "fixture", "--event", "sandbox.lifecycle.updated");
  const dir = join(b.home, "machines", "webhook");
  mkdirSync(dir, { recursive: true });
  writeFileSync(
    join(dir, "life.json"),
    JSON.stringify({
      started: Math.floor(Date.now() / 1000),
      execution: "test-execution",
      build: "test-build",
      template: "test-template",
      tags: ["private=hidden-tag"],
    }),
  );
  b.ok("timeout", "webhook", "--minutes", "5");
  const { body, headers } = await until(() => received);
  const [event] = await s.want(200, "GET", "/events/sandboxes/webhook");
  assert.equal(event.event_category, undefined);
  assert.equal(event.events_ttl_days, undefined);
  const payload = JSON.parse(body);
  assert.deepEqual(payload, {
    ...event,
    event_category: event.eventCategory,
    event_label: event.eventLabel,
    event_data: { ...event.eventData, sandbox_metadata: {} },
    sandbox_id: event.sandboxId,
    sandbox_execution_id: event.sandboxExecutionId,
    sandbox_template_id: event.sandboxTemplateId,
    sandbox_build_id: event.sandboxBuildId,
    sandbox_team_id: event.sandboxTeamId,
    events_ttl_days: 30,
  });
  assert.doesNotMatch(body, /hidden-tag/);
  const signed = createHash("sha256")
    .update("fixture" + body)
    .digest("base64")
    .replace(/=+$/, "");
  assert.equal(headers["e2b-signature"], signed);
});

test("lifecycle reads report the execution and page only recent local and shared events", async (t) => {
  const b = box(t);
  const s = await server(b);
  const dir = join(b.home, "machines", "runner");
  mkdirSync(dir, { recursive: true });
  const started = Date.now() - 5000;
  const execution = "00000000-0000-4000-8000-000000000001";
  const build = "00000000-0000-4000-8000-000000000002";
  writeFileSync(
    join(dir, "life.json"),
    JSON.stringify({
      started: Math.floor(started / 1000),
      started_ms: started,
      execution,
      build,
      cpus: 2,
      memory: 512,
    }),
  );
  const older = (id, days) =>
    JSON.stringify({
      id,
      sandboxId: "runner",
      type: "sandbox.lifecycle.created",
      timestamp: new Date(started - days * 86400000).toISOString(),
    }) + "\n";
  writeFileSync(join(b.home, "events.jsonl"), older("expired", 31) + older("recent", 29));
  writeFileSync(
    join(b.home, "events-shared.jsonl"),
    older("remote-expired", 32) + older("remote", 2),
  );
  b.ok("timeout", "runner", "--minutes", "5");
  const path = "/events/sandboxes/runner";
  const events = await s.want(200, "GET", path);
  assert.deepEqual(
    events.slice(1).map((e) => e.id),
    ["remote", "recent"],
  );
  const [updated] = events;
  assert.equal(updated.type, "sandbox.lifecycle.updated");
  assert.equal(updated.eventCategory, "lifecycle");
  assert.equal(updated.eventLabel, "update");
  assert.equal(updated.version, "v2");
  assert.equal(updated.sandboxTeamId, "local");
  assert.equal(updated.sandboxBuildId, build);
  assert.equal(updated.sandboxExecutionId, execution);
  assert.equal(updated.eventData.execution.started_at, new Date(started).toISOString());
  assert.equal(updated.eventData.execution.vcpu_count, 2);
  assert.equal(updated.eventData.execution.memory_mb, 512);
  assert.ok(updated.eventData.execution.execution_time >= 5000);
  assert.deepEqual(await s.want(200, "GET", path + "?orderAsc=true&offset=1&limit=1"), [events[1]]);
  assert.deepEqual(await s.want(200, "GET", path + "?types=sandbox.lifecycle.updated"), [updated]);
  assert.equal(JSON.parse(b.ok("events", "runner", "--json")).length, 5);
  await s.want(404, "GET", path + "/extra");
  for (const bad of ["limit=", "orderAsc=", "offset=", "limit=3&limit=0", "offset=4294967296"]) {
    await s.want(400, "GET", path + "?" + bad);
  }
});

test("a sandbox is made, seen, paused, woken, copied, saved and ended", { skip }, async (t) => {
  const b = box(t);
  image(b, "tiny");
  const s = await server(b);
  await s.want(404, "POST", "/sandboxes", { templateID: "none" });
  const tiny = await s.want(202, "POST", "/v3/templates", {
    name: "tiny",
    cpuCount: 1,
    memoryMB: 192,
  });
  await s.want(400, "POST", "/sandboxes", {
    templateID: "tiny",
    network: { denyOut: ["example.com"] },
  });

  const ask = {
    templateID: "tiny",
    timeout: 600,
    metadata: { who: "test a" },
    envVars: { GREETING: "hi" },
  };
  const made = await s.want(201, "POST", "/v2/sandboxes", ask, { "Idempotency-Key": "once" });
  const id = made.sandboxID;
  assert.match(id, /^i[a-z0-9]{20}$/);
  assert.ok(made.envdAccessToken);
  const again = await s.want(201, "POST", "/v2/sandboxes", ask, { "Idempotency-Key": "once" });
  assert.equal(again.sandboxID, id);
  // The key stands for that request only, as vibemon keeps it.
  const other = await s.want(
    409,
    "POST",
    "/v2/sandboxes",
    { templateID: "tiny" },
    { "Idempotency-Key": "once" },
  );
  assert.equal(other.error_code, "idempotency_request_mismatch");
  // The old path takes no notice of a key, as vibemon's.
  const unkept = await s.want(201, "POST", "/sandboxes", ask, { "Idempotency-Key": "once" });
  assert.notEqual(unkept.sandboxID, id);
  await s.want(204, "DELETE", `/sandboxes/${unkept.sandboxID}`);
  assert.equal(b.ok("exec", id, "--", "/probe", "env", "GREETING").split("\n")[0], "hi");

  const found = await s.want(
    200,
    "GET",
    `/sandboxes?metadata=${encodeURIComponent("who=test%20a")}&state=running`,
  );
  assert.deepEqual(
    found.map((f) => f.sandboxID),
    [id],
  );
  assert.equal((await s.want(200, "GET", `/v2/sandboxes?metadata=who%3Dnobody`)).length, 0);
  const detail = await s.want(200, "GET", `/sandboxes/${id}`);
  assert.deepEqual(
    [detail.state, detail.templateID, detail.metadata.who],
    ["running", tiny.templateID, "test a"],
  );
  assert.ok(Date.parse(detail.endAt) - Date.parse(detail.startedAt) >= 599_000);

  await s.want(204, "POST", `/sandboxes/${id}/timeout`, { timeout: 1200 });
  const longer = await s.want(200, "GET", `/sandboxes/${id}`);
  assert.ok(Date.parse(longer.endAt) > Date.parse(detail.endAt) + 500_000);
  await s.want(204, "POST", `/sandboxes/${id}/refreshes`, { duration: 10 });
  const [now] = await s.want(200, "GET", `/sandboxes/${id}/metrics`);
  assert.ok(now.cpuCount >= 1 && now.memTotal > 0 && now.diskTotal > 0);
  const many = await s.want(200, "GET", `/sandboxes/metrics?sandbox_ids=${id}`);
  assert.ok(many.sandboxes[id].memUsed > 0);

  const allocation = async () => {
    const { metrics } = await s.want(200, "GET", "/nodes/local", undefined, s.admin);
    return [metrics.allocatedCPU, metrics.allocatedMemoryBytes];
  };
  assert.deepEqual(await allocation(), [detail.cpuCount, detail.memoryMB * 1024 ** 2]);
  await s.want(204, "POST", `/sandboxes/${id}/pause`);
  await s.want(409, "POST", `/sandboxes/${id}/pause`);
  assert.equal((await s.want(200, "GET", `/sandboxes/${id}`)).state, "paused");
  assert.deepEqual(await allocation(), [0, 0]);
  await s.want(201, "POST", `/sandboxes/${id}/connect`, { timeout: 600 });
  await s.want(200, "POST", `/sandboxes/${id}/connect`, { timeout: 600 });
  await s.want(409, "POST", `/sandboxes/${id}/resume`, {});

  const snap = await s.want(201, "POST", `/sandboxes/${id}/snapshots`, { name: "kept" });
  assert.equal(snap.snapshotID, `${snap.snapshotID.split("/")[0]}/kept:default`);
  assert.deepEqual(snap.names, [snap.snapshotID]);
  assert.deepEqual(
    (await s.want(200, "GET", "/snapshots")).map((x) => x.snapshotID),
    [snap.snapshotID],
  );
  // One more machine at a time, as machines are heavy.
  const [fork] = await s.want(201, "POST", `/sandboxes/${id}/fork`, { count: 1, timeout: 60 });
  assert.equal(fork.sandbox.templateID, tiny.templateID);
  await s.want(204, "DELETE", `/sandboxes/${fork.sandbox.sandboxID}`);
  const copy = await s.want(201, "POST", "/sandboxes", { templateID: "kept", timeout: 60 });
  const logs = await s.want(200, "GET", `/sandboxes/${id}/logs`);
  assert.ok(logs.logs.length > 0);
  const newer = await s.want(200, "GET", `/v2/sandboxes/${id}/logs?limit=1&direction=backward`);
  assert.equal(newer.logs.length, 1);
  const events = await s.want(200, "GET", `/events/sandboxes/${id}?orderAsc=true`);
  assert.equal(events[0].type, "sandbox.lifecycle.created");
  assert.equal(events[0].sandboxTemplateId, tiny.templateID);
  assert.equal(events[0].eventLabel, "create");
  const paused = events.find((e) => e.type === "sandbox.lifecycle.paused");
  const resumed = events.find((e) => e.type === "sandbox.lifecycle.resumed");
  assert.ok(paused && resumed);
  assert.match(events[0].sandboxExecutionId, /^[0-9a-f-]{36}$/);
  assert.equal(paused.sandboxExecutionId, events[0].sandboxExecutionId);
  assert.equal(paused.eventData.execution.started_at, events[0].eventData.execution.started_at);
  assert.match(resumed.sandboxExecutionId, /^[0-9a-f-]{36}$/);
  assert.notEqual(resumed.sandboxExecutionId, paused.sandboxExecutionId);
  // The list of teams is a person's, not a key's.
  await s.want(401, "GET", "/teams");
  // A series over the last hour, oldest first: the woken one and the copy.
  const load = await s.want(200, "GET", "/teams/local/metrics");
  assert.equal(load.at(-1).concurrentSandboxes, 2);

  // Without its memory: what is on the disk stays, what ran does not.
  await s.want(204, "POST", `/sandboxes/${id}/pause`, { memory: false });
  await s.want(201, "POST", `/sandboxes/${id}/resume`, { timeout: 600 });
  assert.equal(b.ok("exec", id, "--", "/probe", "read", "/note"), "ctx-tiny\n");

  await s.want(204, "DELETE", `/sandboxes/${id}`);
  await s.want(404, "GET", `/sandboxes/${id}`);
  const counts = await s.want(200, "POST", "/admin/teams/local/sandboxes/kill", undefined, s.admin);
  assert.equal(counts.killedCount, 1);
  await s.want(404, "GET", `/sandboxes/${copy.sandboxID}`);
});

test("a sandbox ends by itself when its time is over", { skip }, async (t) => {
  const b = box(t);
  image(b, "tiny");
  const s = await server(b);
  await s.want(202, "POST", "/v3/templates", { name: "tiny", cpuCount: 1, memoryMB: 192 });
  const short = await s.want(201, "POST", "/sandboxes", { templateID: "tiny", timeout: 3 });
  const sleeper = await s.want(201, "POST", "/sandboxes", {
    templateID: "tiny",
    timeout: 3,
    autoPause: true,
  });
  await until(async () => (await s.ask("GET", `/sandboxes/${short.sandboxID}`)).status === 404);
  await until(
    async () => (await s.want(200, "GET", `/sandboxes/${sleeper.sandboxID}`)).state === "paused",
  );
});

test(
  "a template is built through the server, from files that are sent to it",
  { skip },
  async (t) => {
    const b = box(t);
    image(b, "tiny");
    const s = await server(b);
    const made = await s.want(202, "POST", "/v3/templates", {
      name: "mine:v1",
      cpuCount: 1,
      memoryMB: 192,
    });
    const { templateID: id, buildID } = made;
    assert.match(id, /^[a-z0-9]{20}$/);
    assert.deepEqual([made.names, made.tags], [["local/mine"], ["v1"]]);

    const files = b.folder("files");
    writeFileSync(join(files, "hello"), "sent\n");
    const tar = execFileSync("/usr/bin/tar", ["-czf", "-", "-C", files, "hello"], {
      env: { ...process.env, COPYFILE_DISABLE: "1" },
    });
    const hash = createHash("sha256").update(tar).digest("hex");
    await s.want(400, "GET", `/templates/${id}/files/0123456789abcdef0123`);
    const upload = await s.want(201, "GET", `/templates/${id}/files/${hash}`);
    assert.equal(upload.present, false);
    assert.equal(
      (await fetch(upload.url.replace("signature=", "signature=x"), { method: "PUT", body: tar }))
        .status,
      403,
    );
    assert.equal((await fetch(upload.url, { method: "PUT", body: tar })).status, 200);
    assert.equal((await s.want(201, "GET", `/templates/${id}/files/${hash}`)).present, true);

    await s.want(202, "POST", `/v2/templates/${id}/builds/${buildID}`, {
      fromImage: "tiny",
      steps: [{ type: "COPY", args: ["hello", "/hello"], filesHash: hash }],
    });
    await s.want(400, "POST", `/v2/templates/${id}/builds/${buildID}`, { fromImage: "tiny" });
    // `tiny` has no shell, which a build through the API needs, and it is said so.
    // A build that goes well needs a real base: standin/mac.sh, with MV_DOWNLOAD=1.
    const done = await until(async () => {
      const got = await s.want(200, "GET", `/templates/${id}/builds/${buildID}/status`);
      return got.status !== "building" && got;
    }, 180_000);
    assert.equal(done.status, "error", JSON.stringify(done));
    assert.match(done.reason.message, /^the base image could not be made ready \(exit code \d+\)/);

    // As E2B's TemplateWithBuilds: the sizes are told for each build, not for
    // the template.
    const shown = await s.want(200, "GET", `/templates/${id}`);
    assert.deepEqual(
      shown.builds.map((x) => [x.buildID, x.status, x.cpuCount, x.memoryMB]),
      [[buildID, "error", 1, 192]],
    );
    assert.equal(shown.spawnCount, 0);
    assert.ok((await s.want(200, "GET", "/templates")).some((x) => x.templateID === id));
    await s.want(200, "GET", `/templates/aliases/mine`);
    await s.want(200, "PATCH", "/v2/templates/mine", { public: true });

    // What cannot be done is told as a failed build, with what was said.
    const bad = await s.want(202, "POST", "/v3/templates", { name: "bad" });
    await s.want(202, "POST", `/v2/templates/bad/builds/${bad.buildID}`, {
      fromImage: "tiny",
      steps: [{ type: "RUN", args: ["no-such-program"] }],
    });
    const failed = await until(async () => {
      const got = await s.want(200, "GET", `/templates/bad/builds/${bad.buildID}/status`);
      return got.status !== "building" && got;
    }, 180_000);
    assert.equal(failed.status, "error");
    assert.ok(failed.reason.message.length > 0);
    await s.want(204, "DELETE", "/templates/mine");
    await s.want(404, "GET", "/templates/mine");
  },
);

test("volume JWTs bind team, volume, audience and lifetime", async (t) => {
  const b = box(t);
  const s = await server(b);
  const { volumeID, token } = await s.want(201, "POST", "/volumes", { name: "private" });
  const [header, body, signature] = token.split(".");
  const decode = (v) => JSON.parse(Buffer.from(v, "base64url"));
  assert.deepEqual(decode(header), { alg: "HS256", typ: "JWT" });
  const claims = decode(body);
  assert.equal(claims.volid, volumeID);
  assert.equal(claims.sub, "local");
  assert.equal(claims.teamid, claims.sub);
  assert.equal(claims.iss, "vmon");
  assert.equal(claims.aud, "vmon-volume");
  assert.equal(claims.voltype, "local");
  assert.equal(claims.exp - claims.iat, 86400);
  assert.equal(claims.nbf, claims.iat);
  const seed = readFileSync(join(b.home, "volume-key"), "utf8").trim();
  const key = hkdfSync("sha256", seed, "", "jwt", 32);
  const mac = (text) => createHmac("sha256", key).update(text).digest("base64url");
  assert.equal(signature, mac(header + "." + body));
  const content = (status, value) =>
    s.want(status, "GET", `/volumecontent/${volumeID}/dir?path=/`, undefined, {
      "X-API-KEY": "",
      Authorization: `Bearer ${value}`,
    });
  await content(200, token);
  const sign = (fields) => {
    const text =
      header + "." + Buffer.from(JSON.stringify({ ...claims, ...fields })).toString("base64url");
    return text + "." + mac(text);
  };
  await content(200, sign({ exp: claims.iat + 300 }));
  for (const bad of [
    { exp: claims.iat },
    { nbf: claims.exp },
    { iss: "other" },
    { aud: "access" },
    { teamid: "other" },
    { volid: "other" },
  ]) {
    await content(401, sign(bad));
  }
  await content(401, token + "x");
});

test("volumes and webhooks are made and used through the server", { skip }, async (t) => {
  const b = box(t);
  image(b, "tiny");
  const s = await server(b);
  const volume = await s.want(201, "POST", "/volumes", { name: "data" });
  await s.want(409, "POST", "/volumes", { name: "data" });
  const bearer = { "X-API-KEY": "", Authorization: `Bearer ${volume.token}` };
  const at = (what, path, more = "") =>
    `/volumecontent/${volume.volumeID}/${what}?path=${encodeURIComponent(path)}${more}`;
  await s.want(401, "GET", at("path", "/"), undefined, {
    "X-API-KEY": "",
    Authorization: "Bearer no",
  });
  await s.want(201, "POST", at("dir", "/a/b", "&force=true"), undefined, bearer);
  const put = await s.want(201, "PUT", at("file", "/a/b/note"), "kept in a volume\n", bearer);
  assert.deepEqual([put.name, put.type, put.size], ["note", "file", 17]);
  assert.equal(
    (await s.ask("GET", at("file", "/a/b/note"), undefined, bearer)).text,
    "kept in a volume\n",
  );
  const list = await s.want(200, "GET", at("dir", "/", "&depth=3"), undefined, bearer);
  assert.deepEqual(list.map((x) => x.path).sort(), ["/a", "/a/b", "/a/b/note"]);
  await s.want(200, "PATCH", at("path", "/a/b/note"), { mode: 0o600 }, bearer);

  // A machine may leave links behind; nothing outside is reached through one.
  const inside = join(b.home, "volumes", volume.volumeID);
  symlinkSync("/etc", join(inside, "out"));
  const outside = join(b.folder("outside"), "kept");
  writeFileSync(outside, "outside\n");
  symlinkSync(outside, join(inside, "hosts"));
  await s.want(400, "GET", at("file", "/out/hosts"), undefined, bearer);
  await s.want(400, "GET", at("file", "/hosts"), undefined, bearer);
  // As vibemon: the name is taken, and writing over it would follow the link.
  await s.want(409, "PUT", at("file", "/hosts"), "x", bearer);
  await s.want(400, "PUT", at("file", "/hosts", "&force=true"), "x", bearer);
  assert.equal(readFileSync(outside, "utf8"), "outside\n");
  await s.want(400, "GET", at("file", "/a/../../x"), undefined, bearer);
  await s.want(204, "DELETE", at("path", "/hosts"), undefined, bearer);

  const made = await s.want(201, "POST", "/sandboxes", {
    templateID: "tiny",
    timeout: 60,
    volumeMounts: [{ name: "data", path: "/vol" }],
  });
  assert.equal(
    b.ok("exec", made.sandboxID, "--", "/probe", "read", "/vol/a/b/note"),
    "kept in a volume\n",
  );
  await s.want(409, "DELETE", `/volumes/${volume.volumeID}`);
  await s.want(204, "DELETE", `/sandboxes/${made.sandboxID}`);
  await s.want(204, "DELETE", at("path", "/a"), undefined, bearer);
  await s.want(204, "DELETE", `/volumes/${volume.volumeID}`);
  assert.deepEqual(await s.want(200, "GET", "/volumes"), []);

  const hook = await s.want(201, "POST", "/events/webhooks", {
    name: "h",
    url: "http://127.0.0.1:9/x",
    events: ["sandbox.lifecycle.created"],
    signatureSecret: "a-secret-of-some-length",
  });
  assert.equal(hook.signatureSecret, undefined);
  assert.equal((await s.want(200, "GET", "/events/webhooks")).length, 1);
  await s.want(200, "PATCH", `/events/webhooks/${hook.id}`, { enabled: false });
  assert.equal((await s.want(200, "GET", `/events/webhooks/${hook.id}`)).enabled, false);
  await s.want(200, "GET", `/events/webhooks/${hook.id}/deliveries`);
  await s.want(200, "GET", `/events/webhooks/${hook.id}/stats`);
  await s.want(200, "DELETE", `/events/webhooks/${hook.id}`);
  assert.deepEqual(await s.want(200, "GET", "/events/webhooks"), []);
});

test("the page is the program's own, and may load nothing from elsewhere", async (t) => {
  const b = box(t);
  const s = await server(b);
  const get = async (path) => {
    const r = await fetch(s.base + path);
    assert.equal(r.status, 200, path);
    return { text: await r.text(), policy: r.headers.get("content-security-policy") };
  };
  const page = await get("/");
  assert.match(page.policy, /default-src 'none'; script-src 'self'/);
  assert.match(page.text, /<script src="\/page.js">/);
  assert.doesNotMatch(page.text, /(src|href)="https?:/);
  const script = (await get("/page.js")).text;
  new Function(script);
  // The name of SVG's namespace is the one address in it; nothing is fetched.
  const rest = script.replaceAll("http://www.w3.org/2000/svg", "");
  assert.doesNotMatch(rest, /https?:\/\/|innerHTML|eval\(/);
  assert.match((await get("/page.css")).text, /#screen/);
  assert.doesNotMatch(page.text + script, new RegExp(s.key));
});

test(
  "what a sandbox may reach is what its rules say, and all without rules",
  { skip },
  async (t) => {
    const b = box(t);
    image(b, "tiny");
    const s = await server(b);
    await s.want(202, "POST", "/v3/templates", { name: "tiny", cpuCount: 1, memoryMB: 192 });
    // Whether a page comes from 1.1.1.1.
    const talks = (id) => b.vm("exec", id, "--", "/probe", "talk").code === 0;
    const make = async (more) =>
      (await s.want(201, "POST", "/sandboxes", { templateID: "tiny", timeout: 60, ...more }))
        .sandboxID;
    const end = (id) => s.want(204, "DELETE", `/sandboxes/${id}`);
    const all = ["0.0.0.0/0"];

    const ruled = await make({ network: { allowOut: ["1.1.1.1"], denyOut: all } });
    assert.equal(talks(ruled), true, "the one allowed address");
    await s.want(204, "PUT", `/sandboxes/${ruled}/network`, { denyOut: all });
    assert.equal(talks(ruled), false, "denied while it runs");
    await end(ruled);
    for (const [why, more] of [
      ["another address alone is allowed", { network: { allowOut: ["8.8.8.8"], denyOut: all } }],
      ["all is denied", { network: { denyOut: all } }],
      ["no internet", { allow_internet_access: false }],
    ]) {
      const id = await make(more);
      assert.equal(talks(id), false, why);
      await end(id);
    }
    const shut = await make({ allow_internet_access: false });
    assert.equal((await s.want(200, "GET", `/sandboxes/${shut}`)).allowInternetAccess, false);
    await end(shut);
    assert.equal(talks(await make({})), true, "one without rules");
  },
);

test("the known templates have recipes", (t) => {
  const b = box(t);
  const cuda = b.ok("template", "cuda", "--print");
  assert.match(cuda, /^FROM nvidia\/cuda:13\.0\.3-runtime-ubuntu24\.04/m);
  assert.match(cuda, /ENV VMON_GPUS=1/);
  assert.match(cuda, /COPY gpu-check\.py \/usr\/local\/bin\/vmon-gpu-check/);
  assert.match(cuda, /USER user\nWORKDIR \/home\/user/);
  assert.match(b.ok("built-in", "9"), /cudaMemcpy/);
  assert.match(b.ok("template", "base", "--print"), /^FROM e2bdev\/base\n/);
  assert.match(b.ok("template", "code-interpreter-v1", "--print"), /bash_kernel[^]*ijava/i);
  assert.match(
    b.vm("template", "other").err,
    /known here are base, code-interpreter-v1, .*alpine-uefi/,
  );
});
