// The server, asked as E2B's own programs ask it. The official SDK is not on
// this computer, so these are plain requests in its documented shapes.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, statSync, symlinkSync, readFileSync, writeFileSync } from "node:fs";
import { request } from "node:http";
import { join } from "node:path";
import { test } from "node:test";
import { box, image, server, until } from "./box.mjs";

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

  await s.want(204, "POST", `/sandboxes/${id}/pause`);
  await s.want(409, "POST", `/sandboxes/${id}/pause`);
  assert.equal((await s.want(200, "GET", `/sandboxes/${id}`)).state, "paused");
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
  assert.ok(events.some((e) => e.type === "sandbox.lifecycle.paused"));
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
      (await fetch(upload.url.replace("/uploads/", "/uploads/x"), { method: "PUT", body: tar }))
        .status,
      403,
    );
    assert.equal((await fetch(upload.url, { method: "PUT", body: tar })).status, 200);
    assert.equal((await s.want(201, "GET", `/templates/${id}/files/${hash}`)).present, true);

    await s.want(202, "POST", `/v2/templates/${id}/builds/${buildID}`, {
      fromImage: "tiny",
      steps: [
        { type: "COPY", args: ["hello", "/hello"], filesHash: hash },
        { type: "ENV", args: ["COLOUR", "deep $blue"] },
      ],
    });
    await s.want(400, "POST", `/v2/templates/${id}/builds/${buildID}`, { fromImage: "tiny" });
    const status = () => s.want(200, "GET", `/templates/${id}/builds/${buildID}/status`);
    const done = await until(async () => {
      const got = await status();
      return got.status !== "building" && got;
    }, 180_000);
    assert.equal(done.status, "ready", JSON.stringify(done));
    const box1 = await s.want(201, "POST", "/sandboxes", { templateID: "mine:v1", timeout: 120 });
    assert.equal(b.ok("exec", box1.sandboxID, "--", "/probe", "read", "/hello"), "sent\n");
    assert.equal(
      b.ok("exec", box1.sandboxID, "--", "/probe", "env", "COLOUR").split("\n")[0],
      // vibemon fills $NAME in from what was set before, and nothing sets blue.
      "deep ",
    );
    await s.want(204, "DELETE", `/sandboxes/${box1.sandboxID}`);

    const shown = await s.want(200, "GET", `/templates/${id}`);
    assert.deepEqual(
      [shown.cpuCount, shown.memoryMB, shown.buildCount, shown.spawnCount],
      [1, 192, 1, 1],
    );
    assert.ok((await s.want(200, "GET", "/templates")).some((x) => x.templateID === id));
    await s.want(200, "GET", `/templates/aliases/mine`);
    await s.want(201, "POST", "/templates/tags", { target: "mine", tags: ["old"] });
    assert.deepEqual((await s.want(200, "GET", `/templates/mine/tags`)).map((x) => x.tag).sort(), [
      "default",
      "old",
      "v1",
    ]);
    await s.want(204, "DELETE", "/templates/tags", { name: "mine", tags: ["old"] });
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

test("volumes and webhooks are made and used through the server", { skip }, async (t) => {
  const b = box(t);
  image(b, "tiny");
  const s = await server(b);
  const volume = await s.want(201, "POST", "/volumes", { name: "data" });
  await s.want(409, "POST", "/volumes", { name: "data" });
  const bearer = { "X-API-KEY": "", Authorization: `Bearer ${volume.token}` };
  const at = (what, path, more = "") =>
    `/volumecontent/data/${what}?path=${encodeURIComponent(path)}${more}`;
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
  const inside = join(b.home, "volumes", "data");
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
  await s.want(409, "DELETE", "/volumes/data");
  await s.want(204, "DELETE", `/sandboxes/${made.sandboxID}`);
  await s.want(204, "DELETE", at("path", "/a"), undefined, bearer);
  await s.want(204, "DELETE", "/volumes/data");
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
  assert.match(b.ok("template", "base", "--print"), /^FROM debian:/);
  assert.match(b.ok("template", "code-interpreter-v1", "--print"), /pip install .*ipython/);
  assert.match(
    b.vm("template", "other").err,
    /known here are base, code-interpreter-v1, .*alpine-uefi/,
  );
});
