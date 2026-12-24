// The official e2b package against the server over the stand-in (try.sh).
import assert from "node:assert/strict";
import net from "node:net";
import { Sandbox, Secret, Volume } from "e2b";

let failed = 0;
async function step(name, work) {
  let timer;
  try {
    const late = new Promise(
      (_, no) => (timer = setTimeout(() => no(new Error("too slow")), 20_000)),
    );
    await Promise.race([work(), late]);
    console.log(`ok   ${name}`);
  } catch (e) {
    failed++;
    console.log(
      `FAIL ${name}: ${String(e?.stack ?? e)
        .replaceAll("\n", " | ")
        .slice(0, 900)}`,
    );
  } finally {
    clearTimeout(timer);
  }
}

let box;
await step("create", async () => {
  box = await Sandbox.create("base", {
    timeoutMs: 300_000,
    metadata: { team: "red" },
    envs: { A: "1" },
  });
});
if (!box) process.exit(1);
await step("info", async () => {
  const info = await box.getInfo();
  assert.equal(info.metadata.team, "red");
  assert.equal(info.state, "running");
});
await step("list, page by page", async () => {
  const more = await Sandbox.create("base", { timeoutMs: 300_000 });
  const pages = Sandbox.list({ limit: 1 });
  const first = await pages.nextItems();
  assert.equal(first.length, 1);
  assert.ok(pages.hasNext, "no next page");
  const second = await pages.nextItems();
  assert.equal(second.length, 1);
  assert.notEqual(first[0].sandboxId, second[0].sandboxId);
  await more.kill();
});
await step("run a command", async () => {
  const r = await box.commands.run("echo $A-$((1+1)); echo no >&2");
  assert.equal(r.stdout, "1-2\n");
  assert.equal(r.stderr, "no\n");
});
await step("an exit code", async () => {
  await assert.rejects(box.commands.run("exit 3"), /exit status 3/);
});
await step("background, list, input, kill", async () => {
  const cat = await box.commands.run("cat", { background: true, stdin: true });
  assert.ok((await box.commands.list()).some((p) => p.pid === cat.pid));
  await box.commands.sendStdin(cat.pid, "over\n");
  await box.commands.closeStdin(cat.pid);
  assert.equal((await cat.wait()).stdout, "over\n");
  const nap = await box.commands.run("sleep 30", { background: true });
  assert.ok(await box.commands.kill(nap.pid));
});
await step("a terminal", async () => {
  let seen = "";
  const t = await box.pty.create({
    cols: 80,
    rows: 24,
    onData: (d) => (seen += new TextDecoder().decode(d)),
  });
  await box.pty.sendInput(t.pid, new TextEncoder().encode("echo te''rm\nexit\n"));
  await t.wait();
  assert.match(seen, /term/);
});
await step("files", async () => {
  await box.files.write("/tmp/d/a.txt", "hello");
  assert.equal(await box.files.read("/tmp/d/a.txt"), "hello");
  await box.files.makeDir("/tmp/d/sub");
  assert.deepEqual((await box.files.list("/tmp/d")).map((e) => e.name).sort(), ["a.txt", "sub"]);
  await box.files.rename("/tmp/d/a.txt", "/tmp/d/b.txt");
  assert.equal((await box.files.getInfo("/tmp/d/b.txt")).size, 5);
  await box.files.remove("/tmp/d/b.txt");
  assert.equal(await box.files.exists("/tmp/d/b.txt"), false);
});
await step("many files at once", async () => {
  await box.files.write([
    { path: "/tmp/many/1", data: "one" },
    { path: "/tmp/many/2", data: "two" },
  ]);
  assert.equal(await box.files.read("/tmp/many/2"), "two");
});
await step("files, gzip", async () => {
  await box.files.write("/tmp/z", "z".repeat(100_000), { gzip: true });
  assert.equal((await box.files.read("/tmp/z", { gzip: true })).length, 100_000);
});
await step("watch", async () => {
  await box.files.makeDir("/tmp/w");
  const seen = [];
  const watch = await box.files.watchDir("/tmp/w", (e) => seen.push(e.name));
  await box.files.write("/tmp/w/new", "x");
  for (let i = 0; i < 50 && !seen.includes("new"); i++)
    await new Promise((r) => setTimeout(r, 100));
  await watch.stop();
  assert.ok(seen.includes("new"));
});
await step("signed addresses", async () => {
  await box.files.write("/tmp/signed", "s");
  const url = await box.downloadUrl("/tmp/signed", { useSignatureExpiration: 60_000 });
  assert.equal(await (await fetch(url)).text(), "s");
});
await step("timeout and metrics", async () => {
  await box.setTimeout(120_000);
  assert.ok(Array.isArray(await box.getMetrics()));
});
await step("pause and connect", async () => {
  await box.pause();
  assert.equal((await box.getInfo()).state, "paused");
  await Sandbox.connect(box.sandboxId);
  assert.equal((await box.commands.run("echo back")).stdout, "back\n");
});
await step("requests that meet a sandbox while it wakes", async () => {
  const other = await Sandbox.create("base", { timeoutMs: 300_000 });
  const api = (method, path) =>
    fetch(`${process.env.E2B_API_URL}/sandboxes/${other.sandboxId}${path}`, {
      method,
      headers: { "X-API-KEY": process.env.E2B_API_KEY },
      body: method === "POST" ? "{}" : undefined,
    }).then(async (r) => [r.status, await r.text()]);
  await other.pause();
  // Two at once: one wakes it, the other finds it awake.
  const both = await Promise.all([api("POST", "/connect"), api("POST", "/connect")]);
  assert.deepEqual(both.map(([status]) => status).sort(), [201, 201], JSON.stringify(both));
  await other.pause();
  const waking = api("POST", "/resume");
  await new Promise((r) => setTimeout(r, 300));
  const stopped = await api("DELETE", "");
  const woke = await waking;
  assert.equal(woke[0], 201, JSON.stringify(woke));
  assert.equal(stopped[0], 204, JSON.stringify(stopped));
});
// What a program in a sandbox gets from an address, through its proxy.
const status = async (sandbox, address) =>
  (
    await sandbox.commands.run(
      `curl -s -m 15 -o /dev/null -w '%{http_code} %{http_connect}' ${address} || true`,
    )
  ).stdout;
await step("secrets", async () => {
  await Secret.create("api-token", "v1");
  const info = await Secret.getInfo("api-token");
  assert.equal(info.name, "api-token");
  await Secret.update("api-token", "made-up-v2");
  assert.ok((await Secret.list().nextItems()).some((s) => s.name === "api-token"));
});
await step("network rules, a change of them, and a secret added on the way out", async () => {
  const ruled = await Sandbox.create("base", {
    timeoutMs: 300_000,
    network: {
      allowOut: ["example.com", "postman-echo.com"],
      denyOut: ["0.0.0.0/0"],
      rules: {
        "postman-echo.com": [
          { transform: { headers: { "x-token": "Bearer ${e2b.secrets.api-token}" } } },
        ],
      },
    },
  });
  try {
    assert.equal(await status(ruled, "https://example.com"), "200 200");
    assert.equal(await status(ruled, "http://example.com"), "200 000");
    assert.equal(await status(ruled, "https://example.org"), "000 403");
    // A private address stays shut.
    assert.equal(await status(ruled, "http://10.0.0.1/"), "403 000");
    const echo = await ruled.commands.run("curl -s -m 20 http://postman-echo.com/headers");
    assert.equal(JSON.parse(echo.stdout).headers["x-token"], "Bearer made-up-v2");
    assert.deepEqual((await ruled.getInfo()).network.allowOut, ["example.com", "postman-echo.com"]);
    await ruled.updateNetwork({});
    assert.equal(await status(ruled, "https://example.org"), "200 200");
    await ruled.updateNetwork({ denyOut: ["0.0.0.0/0"] });
    assert.equal((await ruled.getInfo()).allowInternetAccess, true);
    assert.equal(await status(ruled, "https://example.com"), "000 403");
  } finally {
    await ruled.kill();
  }
  // One made without rules has the internet, not this computer's networks, and
  // takes rules later.
  assert.equal(await status(box, "https://example.com"), "200 200");
  for (const inside of [
    "http://127.0.0.1:4999/health",
    "http://192.168.0.1/",
    "http://169.254.169.254/",
  ]) {
    const got = await box.commands.run(
      `curl -s -m 10 --noproxy '' -o /dev/null -w '%{http_code}' ${inside}`,
    );
    assert.equal(got.stdout, "403", inside);
  }
  // Past the proxy there is nothing: the sandbox has no network device.
  assert.equal(await status(box, "--noproxy '*' https://1.1.1.1"), "000 000");
  await box.updateNetwork({ denyOut: ["0.0.0.0/0"] });
  assert.equal(await status(box, "https://example.com"), "000 403");
  await box.updateNetwork({});
  assert.ok(await Secret.destroy("api-token"));
});
await step("an egress proxy that speaks SOCKS5", async () => {
  // A small one, which notes where it was asked to go.
  const went = [];
  const socks = net.createServer((from) => {
    from.once("data", () => {
      from.write(Uint8Array.of(5, 0));
      from.once("data", (ask) => {
        const host = ask.subarray(4, 8).join(".");
        const port = ask.readUInt16BE(8);
        went.push(port);
        const to = net.connect(port, host, () => {
          from.write(Uint8Array.of(5, 0, 0, 1, 0, 0, 0, 0, 0, 0));
          from.pipe(to).pipe(from);
        });
        to.on("error", () => from.destroy());
      });
    });
    from.on("error", () => {});
  });
  await new Promise((done) => socks.listen(1080, "127.0.0.1", done));
  const via = await Sandbox.create("base", {
    timeoutMs: 300_000,
    network: { egressProxy: { address: "127.0.0.1:1080" } },
  });
  try {
    assert.equal(await status(via, "https://example.com"), "200 200");
    assert.deepEqual(went, [443]);
    assert.equal((await via.getInfo()).network.egressProxy.address, "127.0.0.1:1080");
  } finally {
    await via.kill();
    socks.close();
  }
});
await step("the operator's key, this node, draining it, and /init", async () => {
  const api = async (method, path, headers, body) => {
    const r = await fetch(process.env.E2B_API_URL + path, {
      method,
      headers,
      body: body && JSON.stringify(body),
    });
    return { status: r.status, json: await r.json().catch(() => null) };
  };
  const user = { "X-API-KEY": process.env.E2B_API_KEY };
  const admin = { "X-Admin-Token": process.env.ADMIN_KEY };
  assert.equal((await api("GET", "/admin/sandboxes", user)).status, 401);
  assert.equal((await api("GET", "/nodes", user)).status, 401);
  assert.equal((await api("GET", "/admin/sandboxes", admin)).status, 200);
  assert.equal((await api("GET", "/nodes", admin)).json[0].status, "ready");
  assert.equal((await api("POST", "/nodes/local", admin, { status: "draining" })).status, 204);
  await assert.rejects(Sandbox.create("base"), /draining/);
  assert.equal((await api("POST", "/nodes/local", admin, { status: "ready" })).status, 204);
  const inside = {
    "X-Access-Token": box.envdAccessToken,
    "E2b-Sandbox-Id": box.sandboxId,
    "E2b-Sandbox-Port": "49983",
  };
  assert.equal((await api("POST", "/init", inside, { envVars: { LATER: "yes" } })).status, 204);
  assert.equal((await box.commands.run("echo $LATER")).stdout, "yes\n");
});
await step("put files together, freeze and thaw, and what is gone", async () => {
  await box.files.write("/tmp/a", "one ");
  await box.files.write("/tmp/b", "two");
  const inside = {
    "X-Access-Token": box.envdAccessToken,
    "E2b-Sandbox-Id": box.sandboxId,
    "E2b-Sandbox-Port": "49983",
  };
  const post = (path, headers, body) =>
    fetch(process.env.E2B_API_URL + path, {
      method: "POST",
      headers,
      body: body && JSON.stringify(body),
    });
  const made = await post("/files/compose", inside, {
    source_paths: ["/tmp/a", "/tmp/b"],
    destination: "/tmp/whole",
  });
  assert.equal(made.status, 200);
  assert.equal(await box.files.read("/tmp/whole"), "one two");
  assert.equal(await box.files.exists("/tmp/a"), false);
  // A signed upload address does not put files together.
  const signed = new URL(await box.uploadUrl("/tmp/x", { useSignatureExpiration: 60 }));
  const refused = await post(
    `/files/compose${signed.search}`,
    { "E2b-Sandbox-Id": box.sandboxId, "E2b-Sandbox-Port": "49983" },
    {
      source_paths: ["/tmp/whole"],
      destination: "/tmp/y",
    },
  );
  assert.equal(refused.status, 401);

  const ticking = await box.commands.run("while :; do echo >>/tmp/ticks; sleep 0.1; done", {
    background: true,
  });
  const ticks = async () => Number((await box.commands.run("wc -l </tmp/ticks")).stdout);
  await new Promise((done) => setTimeout(done, 1000));
  assert.equal((await post("/freeze", inside)).status, 204);
  // A command after this one still runs: only what ran at the freeze stands still.
  const before = await ticks();
  await new Promise((done) => setTimeout(done, 800));
  assert.equal(await ticks(), before);
  assert.equal((await post("/unfreeze", inside)).status, 204);
  await new Promise((done) => setTimeout(done, 800));
  assert.ok((await ticks()) > before);
  await ticking.kill();
  assert.equal((await post("/fsfreeze", inside)).status, 204);
  assert.equal((await post("/fsthaw", inside)).status, 204);
  assert.equal(
    (await post("/access-tokens", { "X-API-KEY": process.env.E2B_API_KEY })).status,
    410,
  );
});
await step("signing in, and what a token opens", async () => {
  const url = process.env.E2B_API_URL;
  const next = "http://localhost:4567/cb";
  const form = (path, fields) =>
    fetch(url + path, { method: "POST", body: new URLSearchParams(fields), redirect: "manual" });
  assert.equal((await fetch(`${url}/docs/api/cli?next=${encodeURIComponent(next)}`)).status, 200);
  assert.equal((await fetch(`${url}/docs/api/cli?next=http://evil.example/`)).status, 400);
  const wrong = await form("/docs/api/cli", {
    next,
    email: "a@example.test",
    password: "not-it-at-all",
  });
  assert.equal(wrong.status, 401);
  const right = await form("/docs/api/cli", {
    next,
    email: "a@example.test",
    password: process.env.USER_PASSWORD,
  });
  assert.equal(right.status, 302);
  const got = new URL(right.headers.get("location")).searchParams;
  const bearer = { Authorization: `Bearer ${got.get("accessToken")}` };
  const teams = await (await fetch(`${url}/teams`, { headers: bearer })).json();
  assert.equal(teams[0].teamID, process.env.TEAM_ID);
  assert.equal(
    (await fetch(`${url}/sandboxes`, { headers: { ...bearer, "X-Team-ID": "local" } })).status,
    401,
  );
  assert.equal(
    (
      await fetch(`${url}/sandboxes`, {
        headers: { Authorization: `Bearer ${got.get("accessToken")}x` },
      })
    ).status,
    401,
  );
  const refresh = (token) =>
    form("/auth/token", { grant_type: "refresh_token", refresh_token: token });
  const second = await (await refresh(got.get("refreshToken"))).json();
  assert.ok(second.access_token && second.refresh_token);
  // Using the first one again ends both.
  assert.equal((await refresh(got.get("refreshToken"))).status, 400);
  assert.equal((await refresh(second.refresh_token)).status, 400);
  assert.equal((await form("/auth/revoke", { token: "unknown" })).status, 200);
  // The sandbox's own token keeps it alive; the operator may act for a team.
  const own = { "X-Access-Token": box.envdAccessToken, "Content-Type": "application/json" };
  const kept = await fetch(`${url}/sandboxes/${box.sandboxId}/refreshes`, {
    method: "POST",
    headers: own,
    body: "{}",
  });
  assert.equal(kept.status, 204);
  assert.equal((await fetch(`${url}/sandboxes`, { headers: own })).status, 401);
  const acting = { "X-Admin-Token": process.env.ADMIN_KEY, "X-Team-ID": process.env.TEAM_ID };
  assert.equal((await fetch(`${url}/sandboxes`, { headers: acting })).status, 200);
});
await step("a second team has its own things, and only those", async () => {
  const theirs = { apiKey: process.env.TEAM_KEY };
  const other = await Sandbox.create("base", { ...theirs, timeoutMs: 120_000 });
  const url = process.env.E2B_API_URL;
  const api = async (method, path, headers) => {
    const r = await fetch(url + path, { method, headers });
    return { status: r.status, json: await r.json().catch(() => null) };
  };
  const user = { "X-API-KEY": process.env.E2B_API_KEY };
  const team = { "X-API-KEY": process.env.TEAM_KEY };
  const admin = { "X-Admin-Token": process.env.ADMIN_KEY };
  assert.equal((await other.commands.run("echo ours")).stdout, "ours\n");
  await other.files.write("/tmp/team", "x");
  const signed = await other.downloadUrl("/tmp/team", { useSignatureExpiration: 60 });
  assert.equal(await (await fetch(signed)).text(), "x");
  await assert.rejects(Sandbox.create("base", theirs), /at once/);
  const ids = async (headers) =>
    (await api("GET", "/sandboxes", headers)).json.map((s) => s.sandboxID);
  assert.deepEqual(await ids(team), [other.sandboxId]);
  assert.ok(!(await ids(user)).includes(other.sandboxId));
  assert.equal((await api("GET", `/sandboxes/${box.sandboxId}`, team)).status, 404);
  assert.equal((await api("GET", `/sandboxes/${other.sandboxId}`, user)).status, 404);
  const into = (id, headers) =>
    api("GET", "/envs", { ...headers, "E2b-Sandbox-Id": id, "E2b-Sandbox-Port": "49983" });
  assert.equal((await into(box.sandboxId, team)).status, 401);
  assert.equal((await into(other.sandboxId, user)).status, 401);
  await Secret.create("theirs", "v", theirs);
  assert.ok(!(await Secret.list().nextItems()).some((s) => s.name === "theirs"));
  assert.equal((await api("GET", "/teams", team)).json[0].teamID, process.env.TEAM_ID);
  assert.equal((await api("GET", "/api-keys", team)).json.length, 1);
  assert.equal((await api("GET", "/admin/teams", admin)).json.length, 2);
  assert.equal((await api("GET", `/admin/sandboxes/${other.sandboxId}`, admin)).status, 200);
  const counts = (await api("GET", "/admin/sandboxes/running-counts", admin)).json;
  assert.equal(counts.find((c) => c.teamID === process.env.TEAM_ID).runningSandboxCount, 1);
  const all = (await api("GET", "/admin/sandboxes", admin)).json.map((s) => s.sandboxID);
  assert.ok(all.includes(other.sandboxId) && all.includes(box.sandboxId));
  assert.equal((await api("GET", "/admin/cluster", admin)).json.members.length, 1);
  assert.equal((await api("GET", "/clusters/x/rigs", user)).status, 501);
  assert.equal((await api("DELETE", `/admin/teams/${process.env.TEAM_ID}`, admin)).status, 204);
  assert.equal((await api("GET", "/sandboxes", team)).status, 401);
  assert.equal(await box.isRunning(), true);
});
await step("volumes", async () => {
  const v = await Volume.create("vol1");
  await v.writeFile("/x", "vx");
  assert.equal(await v.readFile("/x"), "vx");
  await Volume.destroy(v.volumeId);
});
await step("snapshot", async () => {
  const s = await box.createSnapshot();
  assert.ok(s.snapshotId);
});
await step("a lifetime counts from when the sandbox runs, and ends it", async () => {
  const short = await Sandbox.create("base", { timeoutMs: 2000 });
  assert.equal((await short.commands.run("echo here")).stdout, "here\n");
  await new Promise((r) => setTimeout(r, 4000));
  assert.equal(await short.isRunning(), false);
});
await step("kill", async () => {
  assert.ok(await box.kill());
  assert.equal(await box.isRunning(), false);
});
console.log(`${failed} failed`);
process.exit(failed ? 1 : 0);
