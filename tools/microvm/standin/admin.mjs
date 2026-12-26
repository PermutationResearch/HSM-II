// Who may do what: the operator, people who sign in and teams; and the server's
// own housekeeping.
import assert from "node:assert/strict";
import { execFile, execFileSync, execSync, spawnSync } from "node:child_process";
import { createHash, createHmac, generateKeyPairSync, randomBytes, verify } from "node:crypto";
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { writeFile } from "node:fs/promises";
import { createServer, request } from "node:http";
import { promisify } from "node:util";
import { Sandbox, Secret, Volume } from "e2b";
import { admin, api, cli, done, pause, step, to, url, user } from "./steps.mjs";

const box = await Sandbox.create("base", { timeoutMs: 300_000 });

// /init, freeze and thaw are the server's to call: a sandbox's own address does not have them.
const own = (path, headers) => {
  const { "E2b-Sandbox-Id": id, "E2b-Sandbox-Port": _, ...rest } = headers;
  return [`/sandboxes/${id}/envd${path}`, rest];
};

await step("every known template's user has sudo without a password, as vibemon's", async () => {
  const { execFileSync } = await import("node:child_process");
  const names = ["base", "code-interpreter-v1", "desktop", "ubuntu-systemd", "debian-uefi"];
  for (const name of [...names, "alpine-uefi"]) {
    const recipe = execFileSync(process.env.MICROVM_BIN, ["template", name, "--print"]).toString();
    assert.match(recipe, /user ALL=\(ALL\) NOPASSWD:ALL' >\/etc\/sudoers\.d\/user/, name);
    assert.match(recipe, /(install|add) [^\n]*\bsudo\b/, name);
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
  assert.equal(
    (await api("POST", ...own("/init", inside), { envVars: { LATER: "yes" } })).status,
    204,
  );
  assert.equal((await box.commands.run("echo $LATER")).stdout, "yes\n");
  assert.equal((await api("GET", ...own("/collapse", inside))).status, 405);
  const collapse = await api("POST", ...own("/collapse", inside));
  assert.equal(collapse.status, 200);
  const { regions, chunks, collapsed, alreadyHuge, skipped, elapsedMs } = collapse.json;
  assert.ok(regions > 0);
  for (const n of [regions, chunks, collapsed, alreadyHuge, skipped, elapsedMs]) {
    assert.ok(Number.isSafeInteger(n) && n >= 0);
  }
  assert.equal(chunks, collapsed + alreadyHuge + skipped);
  assert.equal((await box.commands.run("echo $LATER")).stdout, "yes\n");
  // The time, a certificate, a name for the events host, the ids and a new token.
  const at = new Date(Date.now() + 100_000).toISOString();
  // A real certificate, so that the store it is added to stays readable.
  const pem = execSync(
    "openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj /CN=added -keyout /dev/null 2>/dev/null",
    { encoding: "utf8" },
  ).trim();
  const given = {
    timestamp: at,
    caBundle: pem,
    hyperloopIP: "192.0.2.7",
    sandboxId: "me'; false",
    accessToken: "a-token-of-our-own",
  };
  const [initPath, initHeaders] = own("/init", inside);
  const told = await fetch(process.env.E2B_API_URL + initPath, {
    method: "POST",
    headers: initHeaders,
    body: JSON.stringify(given),
  });
  assert.equal(told.status, 204);
  // What envd says of itself.
  const said_ = (name) => told.headers.get(name);
  assert.equal(said_("cache-control"), "no-store");
  assert.deepEqual(Object.keys(JSON.parse(said_("x-envd-defaults"))), [
    "user",
    "workdir",
    "fallback",
  ]);
  assert.ok(Number(said_("x-envd-cpus")) >= 1);
  assert.ok(Number(said_("x-envd-memory")) > 1e6);
  assert.match(said_("x-envd-init-clock-correction"), /^\d+$/);
  assert.equal(said_("x-envd-thaw"), null);
  const [path, headers] = own("/freeze?mode=x", { ...inside, "X-Access-Token": given.accessToken });
  const moded = await api("POST", path, headers);
  assert.deepEqual([moded.status, moded.json.message], [400, "invalid mode: x"]);
  assert.equal((await api("GET", "/envs", inside)).status, 401);
  const renewed = { ...inside, "X-Access-Token": "a-token-of-our-own" };
  assert.equal((await api("GET", "/envs", renewed)).status, 200);
  const shown = await api("GET", `/sandboxes/${box.sandboxId}`, user);
  assert.equal(shown.json.envdAccessToken, "a-token-of-our-own");
  const again = await Sandbox.connect(box.sandboxId);
  const lines = pem.split("\n").length;
  const said = await again.commands.run(
    `date +%s; tail -n ${lines} /etc/ssl/certs/ca-certificates.crt; grep events.e2b /etc/hosts; cat /run/e2b/.E2B_SANDBOX_ID; echo; echo $E2B_EVENTS_ADDRESS`,
  );
  // The guest's clock is this machine's in the test, so it is put back at once.
  execSync("sudo date -s '-100 seconds' >/dev/null");
  const [now, ...rest] = said.stdout.split("\n");
  assert.ok(Number(now) - Date.parse(at) / 1000 < 30, now);
  assert.equal(
    rest.join("\n"),
    `${pem}\n192.0.2.7 events.e2b.local\nme'; false\nhttp://192.0.2.7\n`,
  );
  // A call that is older than the last one changes nothing.
  const old = { timestamp: "2001-01-01T00:00:00Z", envVars: { LATER: "no" } };
  assert.equal((await api("POST", ...own("/init", renewed), old)).status, 204);
  assert.equal((await again.commands.run("echo $LATER")).stdout, "yes\n");
  // A volume of this host comes to a sandbox that runs: only the one asked for
  // is in the folder that the machine shares.
  const ids = {};
  for (const name of ["given", "withheld"])
    ids[name] = (await api("POST", "/volumes", user, { name })).json.volumeID;
  // A mount names its volume in whatever case, as vibemon's does.
  const local = { volumeMounts: [{ path: "/mnt/given", name: "Given" }] };
  const held = await Sandbox.create("base");
  const its = {
    "X-Access-Token": held.envdAccessToken,
    "E2b-Sandbox-Id": held.sandboxId,
    "E2b-Sandbox-Port": "49983",
  };
  assert.equal((await api("POST", ...own("/init", its), local)).status, 401);
  const keyed = { ...its, ...user };
  assert.equal((await api("POST", ...own("/init", keyed), local)).status, 204);
  assert.equal(
    (await held.commands.run("echo in >/mnt/given/a; cat /mnt/given/a", { user: "root" })).stdout,
    "in\n",
  );
  const home = process.env.MICROVM_HOME;
  assert.equal(execSync(`sudo cat ${home}/volumes/${ids.given}/a`, { encoding: "utf8" }), "in\n");
  // What is in any machine's shared folder, a paused one's left-overs included.
  const shared = () =>
    execSync("ls -1 /tmp/mvv.*/ | grep -v -e mvv -e '^$' | sort -u", { encoding: "utf8" });
  assert.equal(shared(), "given\n");
  assert.equal((await api("POST", ...own("/init", keyed), local)).status, 204);
  const other = { volumeMounts: [{ path: "/mnt/given", name: "withheld" }] };
  assert.equal((await api("POST", ...own("/init", keyed), other)).status, 409);
  assert.notEqual((await api("DELETE", `/volumes/${ids.given}`, user)).status, 204);
  // The machine that goes on after a pause has it again.
  await held.pause();
  const woken = await Sandbox.connect(held.sandboxId);
  assert.equal((await woken.commands.run("cat /mnt/given/a", { user: "root" })).stdout, "in\n");
  const second = { volumeMounts: [{ path: "/mnt/second", name: "withheld" }] };
  assert.equal((await api("POST", ...own("/init", keyed), second)).status, 204);
  assert.equal(shared(), "given\nwithheld\n");
  await woken.kill();
  for (const id of Object.values(ids))
    assert.equal((await api("DELETE", `/volumes/${id}`, user)).status, 204);
  // Processors are taken out and put back.
  const cpus = () => execSync("cat /tmp/cpus/cpu*/online", { encoding: "utf8" });
  assert.equal((await api("POST", ...own("/init", renewed), { cpuCount: 2 })).status, 204);
  assert.equal(cpus(), "1\n0\n0\n");
  assert.equal((await api("GET", `/sandboxes/${box.sandboxId}`, user)).json.cpuCount, 2);
  assert.equal((await api("POST", ...own("/init", renewed), { cpuCount: 5 })).status, 400);
  assert.equal(cpus(), "1\n0\n0\n");
  assert.equal((await api("POST", ...own("/init", renewed), { cpuCount: 4 })).status, 204);
  assert.equal(cpus(), "1\n1\n1\n");
  assert.equal((await api("POST", ...own("/init", renewed), { hyperloopIP: "a b" })).status, 400);
  // Back to the token it had, for what follows.
  const back = { accessToken: box.envdAccessToken };
  assert.equal((await api("POST", ...own("/init", renewed), back)).status, 204);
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
  // The form comes back with the email that was typed.
  assert.match(await wrong.text(), /value="a@example.test"/);
  const failed = await fetch(`${url}/docs/api/cli?error=no%20luck`);
  assert.match(await failed.text(), /<title>Sign-in failed<\/title>.*no luck/s);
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
  assert.equal(teams[0].isDefault, true);
  // The key that comes with a team works, and is the same the next time.
  const byKey = { "X-API-KEY": teams[0].apiKey };
  assert.equal((await fetch(`${url}/sandboxes`, { headers: byKey })).status, 200);
  const later = await (await fetch(`${url}/teams`, { headers: bearer })).json();
  assert.equal(later[0].apiKey, teams[0].apiKey);
  // A key that a person makes has their name on it.
  const theirKey = await (
    await fetch(`${url}/api-keys`, {
      method: "POST",
      headers: { ...bearer, "Content-Type": "application/json" },
      body: JSON.stringify({ name: "mine" }),
    })
  ).json();
  assert.equal(theirKey.createdBy.email, "a@example.test");
  await fetch(`${url}/api-keys/${theirKey.id}`, { method: "DELETE", headers: bearer });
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
  const elsewhere = new URL(
    (
      await form("/docs/api/cli", {
        next,
        email: "a@example.test",
        password: process.env.USER_PASSWORD,
      })
    ).headers.get("location"),
  ).searchParams.get("refreshToken");
  const done = await fetch(`${url}/docs/api/cli?state=success&email=a%40example.test`);
  assert.match(await done.text(), /signed in as a@example.test/);
  const second = await (await refresh(got.get("refreshToken"))).json();
  assert.ok(second.access_token && second.refresh_token);
  // Using the first one again ends every sign-in of theirs, as vibemon does.
  assert.equal((await refresh(got.get("refreshToken"))).status, 400);
  assert.equal((await refresh(second.refresh_token)).status, 400);
  assert.equal((await refresh(elsewhere)).status, 400);
  assert.equal((await form("/auth/revoke", { token: "unknown" })).status, 200);
  // Of two programs that present one token at once, one is renewed, and the
  // other shows that it was copied.
  const shared = new URL(
    (
      await form("/docs/api/cli", {
        next,
        email: "a@example.test",
        password: process.env.USER_PASSWORD,
      })
    ).headers.get("location"),
  ).searchParams.get("refreshToken");
  const both = await Promise.all([refresh(shared), refresh(shared)]);
  assert.deepEqual(both.map((r) => r.status).sort(), [200, 400]);
  for (const [method, path] of [
    ["POST", "/access-tokens"],
    ["DELETE", "/access-tokens/abc"],
  ]) {
    const gone = await fetch(url + path, { method });
    assert.equal(gone.status, 410);
    assert.match((await gone.json()).message, /E2B_ACCESS_TOKEN is deprecated/);
  }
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
  await assert.rejects(
    Sandbox.create("base", theirs),
    /maximum number of concurrent E2B sandboxes \(1\)/,
  );
  const ids = async (headers) =>
    (await api("GET", "/sandboxes", headers)).json.map((s) => s.sandboxID);
  assert.deepEqual(await ids(team), [other.sandboxId]);
  const history = `/events/sandboxes/${other.sandboxId}`;
  const created = (await api("GET", history, team)).json.find(
    (e) => e.type === "sandbox.lifecycle.created",
  );
  assert.equal(created.sandboxTeamId, process.env.TEAM_ID);
  assert.deepEqual((await api("GET", history, user)).json, []);
  assert.ok(!(await ids(user)).includes(other.sandboxId));
  assert.equal((await api("GET", `/sandboxes/${box.sandboxId}`, team)).status, 404);
  assert.equal((await api("GET", `/sandboxes/${other.sandboxId}`, user)).status, 404);
  const into = (id, headers) =>
    api("GET", "/envs", { ...headers, "E2b-Sandbox-Id": id, "E2b-Sandbox-Port": "49983" });
  assert.equal((await into(box.sandboxId, team)).status, 401);
  assert.equal((await into(other.sandboxId, user)).status, 401);
  await Secret.create("theirs", "v", theirs);
  assert.ok(!(await Secret.list().nextItems()).some((s) => s.name === "theirs"));
  // As vibemon: the list of teams is for a person who signed in, not for a key.
  assert.equal((await api("GET", "/teams", team)).status, 401);
  // Keys are not looked after with a key of the team, as vibemon has it.
  assert.equal((await api("GET", "/api-keys", team)).status, 401);
  assert.equal((await api("POST", "/api-keys", team)).status, 401);
  const acting = { ...admin, "X-Team-ID": process.env.TEAM_ID };
  // Its own, and the one that `/teams` made for the person above.
  assert.equal((await api("GET", "/api-keys", acting)).json.length, 2);
  assert.equal((await api("GET", "/admin/teams", admin)).json.length, 2);
  assert.equal((await api("GET", `/admin/sandboxes/${other.sandboxId}`, admin)).status, 200);
  const counts = (await api("GET", "/admin/sandboxes/running-counts", admin)).json;
  assert.equal(counts[process.env.TEAM_ID], 1);
  const all = (await api("GET", "/admin/sandboxes", admin)).json.map((s) => s.sandboxID);
  assert.ok(all.includes(other.sandboxId) && all.includes(box.sandboxId));
  assert.equal((await api("GET", "/admin/cluster", admin)).json.members.length, 1);
  for (const [method, path] of [
    ["GET", "rigs"],
    ["PUT", "rigs/r/capacity"],
    ["GET", "rigs/r/instances"],
    ["GET", "rigs/r/errors"],
    ["DELETE", "rigs/instances/i?decrementDesired=true"],
  ]) {
    assert.equal((await api(method, `/clusters/x/${path}`, user)).status, 401, path);
    const r = await api(method, `/clusters/x/${path}`, admin);
    assert.deepEqual([r.status, r.json.message], [501, "Not implemented by this deployment"], path);
  }
  const theirTeam = `/admin/teams/${process.env.TEAM_ID}?force=true`;
  const gone = (await api("DELETE", theirTeam, admin)).json;
  assert.deepEqual(
    [gone.teamID, gone.slug, gone.killedSandboxes, gone.apiKeys >= 2, gone.secrets],
    [process.env.TEAM_ID, "acme", 1, true, 1],
  );
  assert.equal((await api("GET", "/sandboxes", team)).status, 401);
  assert.equal(await box.isRunning(), true);
});

// A web server in the sandbox: it says which Host it was asked by, and echoes
// what comes over an upgraded line.
const web = `
require("http")
  .createServer((q, s) => s.end(q.headers.host))
  .on("upgrade", (q, sock) => {
    sock.write("HTTP/1.1 101 Switching Protocols\\r\\nUpgrade: websocket\\r\\nConnection: Upgrade\\r\\n\\r\\n");
    sock.pipe(sock);
  })
  .listen(8080);
`;
const serveIn = async (sandbox) => {
  await sandbox.files.write("/tmp/web.js", web);
  await sandbox.commands.run(`${process.execPath} /tmp/web.js`, { background: true });
  await pause(700);
};

await step("a sandbox that asks for MCP, and the recipe of its gateway", async () => {
  // The SDK then runs `mcp-gateway` in it; the server has only to make it.
  const made = await api("POST", "/sandboxes", user, { templateID: "base", mcp: {} });
  assert(made.status === 201, made.text);
  await api("DELETE", `/sandboxes/${made.json.sandboxID}`);
  const recipe = cli("template", "mcp-gateway", "--print");
  assert(recipe.includes("sh /tmp/mcp-gateway/install.sh"), recipe);
});

await step("an upgraded line to a port of a sandbox", async () => {
  await serveIn(box);
  const line = request({
    host: "127.0.0.1",
    port: new URL(url).port,
    path: `/sandboxes/${box.sandboxId}/ports/8080/`,
    headers: { ...user, Connection: "Upgrade", Upgrade: "websocket" },
  });
  const got = await new Promise((yes, no) => {
    line.on("upgrade", (r, sock) => {
      sock.once("data", (d) => {
        sock.destroy();
        yes([r.statusCode, String(d)]);
      });
      sock.write("ping");
    });
    line.on("response", (r) => no(new Error(`${r.statusCode}`)));
    line.on("error", no);
    line.end();
  });
  assert.deepEqual(got, [101, "ping"]);
});
await step("a masked Host", async () => {
  const masked = await Sandbox.create("base", {
    timeoutMs: 60_000,
    network: { maskRequestHost: "localhost:${PORT}" },
  });
  await serveIn(masked);
  const r = await api("GET", `/sandboxes/${masked.sandboxId}/ports/8080/`);
  assert.equal(r.text, "localhost:8080");
  await masked.kill();
});
await step("teams and people, from the command line", async () => {
  const id = cli("team", "create", "beta");
  assert.match(cli("team", "list"), new RegExp(`${id}\tbeta\tbeta\tsandboxes=100 builds=20 `));
  const key = { "X-API-KEY": cli("team", "key", id, "ci") };
  cli("team", "block", id);
  // A blocked team may look, and change nothing, as vibemon has it.
  assert.equal((await api("GET", "/sandboxes", key)).status, 200);
  const stopped = await api("POST", "/sandboxes", key, { templateID: "base" });
  assert.deepEqual([stopped.status, stopped.json.message], [403, "team is blocked"]);
  assert.match(cli("team", "list"), /BLOCKED/);
  cli("team", "unblock", id);
  assert.equal((await api("GET", "/sandboxes", key)).status, 200);
  cli("team", "limit", id, "vcpus=1", "hours=1");
  const big = await api("POST", "/sandboxes", key, { templateID: "base" });
  assert.match(big.text, /Template requires 2 vCPUs, the team limit is 1/);
  cli("team", "limit", id, "vcpus=0", "memory=64");
  const hungry = await api("POST", "/sandboxes", key, { templateID: "base" });
  assert.match(hungry.text, /Template requires \d+ MiB of memory, the team limit is 64 MiB/);
  cli("team", "limit", id, "memory=0");
  const long = await api("POST", "/sandboxes", key, { templateID: "base", timeout: 3601 });
  assert.match(long.text, /greater than 1 hours/);
  const small = await api("POST", "/sandboxes", key, { templateID: "base", timeout: 60 });
  assert.equal(small.status, 201, small.text);
  const longer = `/sandboxes/${small.json.sandboxID}/timeout`;
  // A timeout past the longest lifetime is cut to it, as E2B does.
  assert.equal((await api("POST", longer, key, { timeout: 3601 })).status, 204);
  const cut = await api("GET", `/sandboxes/${small.json.sandboxID}`, key);
  assert.ok(Date.parse(cut.json.endAt) - Date.parse(cut.json.startedAt) <= 3_600_000, cut.text);
  assert.equal((await api("POST", longer, key, { timeout: 120 })).status, 204);
  await api("DELETE", `/sandboxes/${small.json.sandboxID}`, key);
  cli("team", "limit", id, "builds=1", "hours=0");
  const first = await api("POST", "/v3/templates", key, { name: "slow1" });
  const second = await api("POST", "/v3/templates", key, { name: "slow2" });
  const go = (made, name) =>
    api("POST", `/v2/templates/${name}/builds/${made.json.buildID}`, key, {
      fromImage: "base",
      steps: [{ type: "RUN", args: ["sleep 20"] }],
    });
  assert.equal((await go(first, "slow1")).status, 202);
  await waitForSleep(`/templates/slow1/builds/${first.json.buildID}`, key);
  const full = await go(second, "slow2");
  assert.equal(full.status, 429);
  assert.match(full.json.message, /maximum number of concurrent template builds \(1\)/);
  const cancelled = await api("POST", `/admin/teams/${id}/builds/cancel`, admin);
  assert.equal(cancelled.json.cancelledCount, 1, cancelled.text);
  // A template that is deleted takes its running build with it.
  assert.equal((await go(second, "slow2")).status, 202);
  await waitForSleep(`/templates/slow2/builds/${second.json.buildID}`, key);
  const where = execFileSync(
    "sudo",
    ["find", "/tmp/mv", "-path", `*builds/${second.json.buildID}/pid`],
    { encoding: "utf8" },
  ).trim();
  const group = execFileSync("sudo", ["cat", where], { encoding: "utf8" }).trim();
  assert.match(group, /^[1-9]\d+$/);
  const going = () => {
    try {
      execFileSync("sudo", ["kill", "-0", "--", `-${group}`], { stdio: "ignore" });
      return true;
    } catch {
      return false;
    }
  };
  assert.ok(going());
  assert.equal((await api("DELETE", "/templates/slow2", key)).status, 204);
  for (let i = 0; i < 50 && going(); i++) await pause(100);
  assert.ok(!going());
  cli("user", "create", "b@example.test");
  cli("user", "add", "b@example.test", id);
  assert.match(cli("user", "list"), /b@example\.test/);
  const next = "http://localhost:1/x";
  const r = await fetch(`${url}/docs/api/cli`, {
    method: "POST",
    body: new URLSearchParams({
      next,
      email: "b@example.test",
      password: process.env.USER_PASSWORD,
    }),
    redirect: "manual",
  });
  const token = new URL(r.headers.get("location")).searchParams.get("accessToken");
  const bearer = { Authorization: `Bearer ${token}`, "X-Team-ID": id };
  // Every team the person is in, the first of them the default.
  const joined = (await api("GET", "/teams", bearer)).json;
  assert.deepEqual(
    joined.map((t) => [t.teamID === id, t.isDefault]),
    [
      [false, true],
      [true, false],
    ],
  );
  cli("user", "delete", "b@example.test");
  assert.equal((await api("GET", "/teams", bearer)).status, 401);

  // The operator makes and takes away keys of a team.
  const made = await api("POST", `/admin/teams/${id}/api-keys`, admin, { name: "op" });
  assert.equal(made.status, 201);
  const theirs = { "X-API-KEY": made.json.key };
  assert.equal((await api("GET", "/sandboxes", theirs)).status, 200);
  assert.equal(
    (await api("DELETE", `/admin/teams/${id}/api-keys/${made.json.id}`, admin)).status,
    204,
  );
  assert.equal((await api("GET", "/sandboxes", theirs)).status, 401);

  // A team's template is its own until it is public.
  assert.equal((await api("POST", "/v3/templates", key, { name: "betas" })).status, 202);
  const other = { "X-API-KEY": cli("team", "key", cli("team", "create", "gamma"), "ci") };
  assert.equal((await api("GET", "/templates/betas", key)).status, 200);
  assert.equal((await api("GET", "/templates/betas")).status, 200);
  assert.equal((await api("GET", "/templates/betas", other)).status, 404);
  assert.equal((await api("DELETE", "/templates/betas", other)).status, 404);
  // Each team has names of its own: another's "betas" is another template.
  const theirBetas = await api("POST", "/v3/templates", other, { name: "betas" });
  assert.equal(theirBetas.status, 202, theirBetas.text);
  const kept = theirBetas.json.templateID;
  assert.notEqual(kept, "betas");
  assert.deepEqual([theirBetas.json.names, theirBetas.json.aliases], [["gamma/betas"], ["betas"]]);
  const mine = await api("GET", "/templates/betas", other);
  assert.deepEqual(
    [mine.status, mine.json.templateID, mine.json.names],
    [200, kept, ["gamma/betas"]],
  );
  const ours = (await api("GET", "/templates/betas", key)).json.templateID;
  assert.notEqual(ours, kept);
  assert.equal((await api("GET", `/templates/${kept}`, other)).status, 200);
  assert.deepEqual(
    (await api("GET", "/templates", other)).json.map((t) => t.templateID).includes(ours),
    false,
  );
  assert.equal((await api("DELETE", "/templates/betas", other)).status, 204);
  assert.equal((await api("GET", "/templates/betas", key)).status, 200);
  // TEAM/NAME reaches one's own, and a template kept before names were apart is found.
  const gamma = (await api("POST", "/v3/templates", other, { name: "gamma/older" })).json;
  const json = `${process.env.MICROVM_HOME}/templates/older.json`;
  const old = JSON.parse(execSync(`sudo cat ${json}`, { encoding: "utf8" }));
  assert.deepEqual(gamma.aliases, ["older"]);
  assert.equal(old.alias, undefined);
  for (const name of ["older", "gamma%2Folder"]) {
    const found = await api("GET", `/templates/${name}`, other);
    assert.deepEqual([found.status, found.json.templateID], [200, gamma.templateID], name);
  }
  assert.equal((await api("DELETE", "/templates/gamma%2Folder", other)).status, 204);
  assert.equal((await api("PATCH", "/templates/betas", key, { public: true })).status, 200);
  // Public: known to others, and still not theirs to look after.
  assert.equal((await api("GET", "/templates/betas", other)).status, 403);

  // Is a name free: 404 where it is, 403 where it is another team's.
  const alias = (name, who) => api("GET", `/templates/aliases/${name}`, who);
  const betas = (await api("GET", "/templates/betas", key)).json.templateID;
  assert.deepEqual((await alias("betas", key)).json, { templateID: betas, public: true });
  assert.equal((await alias("betas", other)).status, 403);
  assert.equal((await alias("betas:nightly", key)).status, 404);
  assert.equal((await alias("no-such", key)).status, 404);
  const wrong = await alias("be.tas", key);
  assert.equal(wrong.status, 400);
  assert.equal(
    wrong.json.message,
    "Invalid alias: invalid alias 'be.tas': must match ^[a-z0-9-_]+$",
  );
  const named = await api("POST", "/v3/templates", key, { name: "no dots.here" });
  assert.equal(named.status, 400);
  assert.equal(
    named.json.message,
    "Invalid name: invalid alias 'no dots.here': must match ^[a-z0-9-_]+$",
  );

  // Tags, as vibemon takes and refuses them.
  const listed = async () =>
    (await api("GET", "/templates/betas/tags", key)).json.map((t) => t.tag).sort();
  const refused = async (method, body, status, message) => {
    const got = await api(method, "/templates/tags", key, body);
    assert.equal(got.status, status);
    assert.equal(got.json.message, message);
  };
  assert.deepEqual(await listed(), ["default"]);
  const tagged = await api("POST", "/templates/tags", key, { target: "betas", tags: ["V1", "v1"] });
  assert.equal(tagged.status, 201);
  assert.deepEqual(tagged.json, { tags: ["v1"], buildID: "00000000-0000-0000-0000-000000000000" });
  assert.deepEqual(await listed(), ["default", "v1"]);
  await refused("POST", { target: "betas", tags: [] }, 400, "tags must not be empty");
  await refused(
    "POST",
    { target: "betas", tags: ["no spaces"] },
    400,
    "invalid tag 'no spaces': must match ^[a-z0-9-_.]+$",
  );
  await refused(
    "POST",
    { target: "betas:gone", tags: ["v2"] },
    404,
    "tag 'gone' does not exist for template 'betas'",
  );
  await refused(
    "DELETE",
    { name: "betas", tags: ["default"] },
    400,
    "the 'default' tag cannot be deleted",
  );
  await refused(
    "DELETE",
    { name: "betas", tags: ["v9"] },
    404,
    "none of the tags exist for template 'betas'",
  );
  assert.equal(
    (await api("DELETE", "/templates/tags", key, { name: "betas", tags: ["v1"] })).status,
    204,
  );
  assert.deepEqual(await listed(), ["default"]);
});
await step("a sandbox keeps itself alive, and only itself", async () => {
  const own = `http://self.microvm.internal/sandboxes/${box.sandboxId}`;
  const curl = async (path, more = "") => {
    const r = await box.commands.run(
      `curl -s -m 10 -o /dev/null -w '%{http_code}' -H 'X-Access-Token: ${box.envdAccessToken}' ${more} ${path}`,
    );
    return r.stdout;
  };
  const before = (await box.getInfo()).endAt;
  const json = "-X POST -H 'Content-Type: application/json' -d '{\"duration\":900}'";
  assert.equal(await curl(`${own}/refreshes`, json), "204");
  assert.ok((await box.getInfo()).endAt > before);
  assert.equal(await curl(own), "200");
  assert.equal(await curl("http://self.microvm.internal/sandboxes"), "403");
  assert.equal(await curl(`${own}/pause`, "-X POST"), "403");
});
await step("a volume's name, as vibemon takes it", async () => {
  const no = async (name, status, message) => {
    const r = await api("POST", "/volumes", user, { name });
    assert.deepEqual([r.status, r.json.message], [status, message], name);
  };
  await no("a b", 400, "Volume name must match ^[a-zA-Z0-9_-]+$");
  await no("../up", 400, "Volume name must match ^[a-zA-Z0-9_-]+$");
  await no("x".repeat(256), 400, "Volume name must be 1-255 characters");
  for (const name of ["My_Data", "y".repeat(255)]) {
    const made = await api("POST", "/volumes", user, { name });
    assert.equal(made.status, 201, name);
    assert.equal((await api("GET", `/volumes/${made.json.volumeID}`, user)).json.name, name);
    assert.equal((await api("DELETE", `/volumes/${made.json.volumeID}`, user)).status, 204, name);
  }
  // As vibemon, a name is taken whatever its case. The folder is named by the
  // ID and not by the name.
  const made = (await api("POST", "/volumes", user, { name: "Data" })).json;
  assert.match(made.volumeID, /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-a[0-9a-f]{3}-[0-9a-f]{12}$/);
  const again = await api("POST", "/volumes", user, { name: "data" });
  assert.deepEqual(
    [again.status, again.json.message],
    [409, "Volume with name 'data' already exists"],
  );
  const folders = execSync(`sudo ls ${process.env.MICROVM_HOME}/volumes`).toString().split("\n");
  assert.ok(folders.includes(made.volumeID), folders.join());
  assert.equal((await api("GET", `/volumes/${made.volumeID}`, user)).json.name, "Data");
  // As vibemon, an address takes the ID and not the name.
  assert.equal((await api("GET", "/volumes/Data", user)).status, 404);
  assert.equal((await api("DELETE", `/volumes/${made.volumeID}`, user)).status, 204);
});
await step("a volume made before volumes had IDs keeps its name as its ID", async () => {
  // As the tool made it then: a folder of its name, a capital written `=d`.
  execSync(`sudo mkdir -p ${process.env.MICROVM_HOME}/volumes/=old-one`);
  execSync(`echo kept | sudo tee ${process.env.MICROVM_HOME}/volumes/=old-one/a >/dev/null`);
  const got = (await api("GET", "/volumes/Old-one", user)).json;
  assert.deepEqual([got.volumeID, got.name], ["Old-one", "Old-one"]);
  const read = await fetch(`${process.env.E2B_API_URL}/volumecontent/Old-one/file?path=/a`, {
    headers: { Authorization: `Bearer ${got.token}` },
  });
  assert.equal(await read.text(), "kept\n");
  assert.equal((await api("POST", "/volumes", user, { name: "old-one" })).status, 409);
  // Two that an earlier build let differ only in case both go on.
  execSync(`sudo mkdir -p ${process.env.MICROVM_HOME}/volumes/old-one`);
  const names = (await api("GET", "/volumes", user)).json.map((v) => v.name);
  assert.ok(names.includes("Old-one") && names.includes("old-one"), names.join());
  for (const name of ["Old-one", "old-one"]) {
    assert.equal((await api("DELETE", `/volumes/${name}`, user)).status, 204, name);
    assert.equal((await api("GET", `/volumes/${name}`, user)).status, 404, name);
  }
});
await step("a volume's token, which holds for a day", async () => {
  let tok = (await api("POST", "/volumes", user, { name: "tok" })).json.volumeID;
  const given = (await api("GET", `/volumes/${tok}`)).json.token;
  const list = (token) =>
    api("GET", `/volumecontent/${tok}/dir?path=/`, { Authorization: `Bearer ${token}` });
  assert.equal((await list(given)).status, 200);
  // No key opens a volume's files, and a token opens only its own.
  const refused = async (headers) => {
    const got = await fetch(`${process.env.E2B_API_URL}/volumecontent/${tok}/dir?path=/`, {
      headers,
    });
    return [got.status, (await got.json()).message];
  };
  assert.deepEqual(await refused({ "X-API-KEY": process.env.E2B_API_KEY }), [
    401,
    "missing volume token",
  ]);
  const other = (await api("POST", "/volumes", user, { name: "other" })).json;
  const theirs = other.token;
  assert.deepEqual(await refused({ Authorization: `Bearer ${theirs}` }), [
    403,
    "token is not valid for this volume",
  ]);
  await api("DELETE", `/volumes/${other.volumeID}`);
  // A token of a volume that is gone does not open another of its name.
  await api("DELETE", `/volumes/${tok}`);
  const first = tok;
  tok = (await api("POST", "/volumes", user, { name: "tok" })).json.volumeID;
  assert.notEqual(tok, first);
  assert.equal((await list(given)).status, 401);
  const as = async (headers) => (await api("GET", "/sandboxes", headers)).json.message;
  assert.equal(await as({ "X-Admin-Token": "no" }), "Invalid admin token");
  assert.match(
    await as({ "X-Admin-Token": process.env.ADMIN_KEY }),
    /X-Team-ID header is required/,
  );
  const [header, payload, mac] = given.split(".");
  const claims = JSON.parse(Buffer.from(payload, "base64url"));
  assert.equal(claims.volid, first);
  assert.equal(claims.aud, "vmon-volume");
  const now = Math.floor(Date.now() / 1000);
  assert.ok(Math.abs(claims.exp - now - 86_400) < 60);
  const changed = Buffer.from(JSON.stringify({ ...claims, volid: tok })).toString("base64url");
  assert.equal((await list(`${header}.${changed}.${mac}`)).status, 401);
  // Existing clients retain legacy tokens up to their signed expiry.
  const key = cli("key");
  const signed = (at) =>
    `${at}.${createHmac("sha256", key).update(`:volume:${tok}:${at}`).digest("hex")}`;
  assert.equal((await list(signed(now + 60))).status, 200);
  assert.equal((await list(signed(now - 60))).status, 401);
  assert.equal((await api("DELETE", `/volumes/${tok}`)).status, 204);
});
await step("fetching the guest kernel, only with the right hash", async () => {
  writeFileSync("/tmp/a-kernel", "not really a kernel");
  const hash = createHash("sha256").update("not really a kernel").digest("hex");
  const to = "/tmp/mv/fetched-kernel";
  const fetched = (sum) =>
    execSync(
      `sudo env MICROVM_HOME=${process.env.MICROVM_HOME} MICROVM_KERNEL=${to} ${process.env.MICROVM_BIN} kernel --from file:///tmp/a-kernel --sha256 ${sum} 2>&1`,
      { encoding: "utf8" },
    );
  assert.throws(() => fetched("0".repeat(64)), /is not used|Command failed/);
  assert.throws(() => execSync(`sudo test -e ${to}`));
  assert.match(fetched(hash), /fetched-kernel/);
  assert.equal(execSync(`sudo cat ${to}`, { encoding: "utf8" }), "not really a kernel");
  assert.match(fetched(hash), /there already/);
});
await step(
  "run fetches the pinned kernel itself when there is none, unless told not to",
  async () => {
    const home = "/tmp/mv/no-kernel-home";
    const own = `${home}/.local/share/microvm/kernel`;
    const there = `${home}/.local/share/microvm/assets/Image-arm64`;
    const pinned = "69d1b1235381ec50f1b45cf771a7dff4a9013d452833ab34682d6283e2114010";
    const hash = () => execSync(`sudo sha256sum ${there}`, { encoding: "utf8" }).split(" ")[0];
    const run = (...set) =>
      spawnSync(
        "sudo",
        [
          "env",
          "-u",
          "MICROVM_KERNEL",
          `HOME=${home}`,
          `MICROVM_HOME=${process.env.MICROVM_HOME}`,
          `MV_GUEST=${process.env.MV_GUEST}`,
          ...set,
          process.env.MICROVM_BIN,
          "run",
          "--dir",
          "/tmp/mv/no-kernel-folder",
          "--",
          "echo",
          "started",
        ],
        { encoding: "utf8" },
      );
    execSync(`sudo mkdir -p ${home} /tmp/mv/no-kernel-folder`);
    const off = run("MICROVM_FETCH_KERNEL=0");
    assert.notEqual(off.status, 0);
    assert.match(off.stderr, /no guest kernel/);
    assert.notEqual(run("MICROVM_KERNEL=/tmp/mv/nowhere").status, 0, "a named place must hold one");
    assert.equal(spawnSync("sudo", ["test", "-e", there]).status, 1);
    const on = run();
    assert.equal(on.status, 0, on.stderr);
    assert.equal(on.stdout, "started\n");
    assert.match(on.stderr, /fetching https:.*MICROVM_FETCH_KERNEL=0/);
    assert.equal(hash(), pinned);
    const began = Date.now();
    assert.doesNotMatch(run().stderr, /fetching/);
    console.log(`     a start that checks the kept kernel took ${Date.now() - began} ms in all`);
    execSync(`echo spoiled | sudo tee -a ${there} >/dev/null`);
    const kept = run("MICROVM_FETCH_KERNEL=0");
    assert.match(kept.stderr, /does not have its hash/);
    assert.notEqual(hash(), pinned, "fetched although told not to");
    const again = run();
    assert.equal(again.status, 0, again.stderr);
    assert.match(again.stderr, /does not have its hash; fetching/);
    assert.equal(hash(), pinned);
    // One's own kernel is taken as it is.
    execSync(`echo mine | sudo tee ${own} >/dev/null`);
    assert.doesNotMatch(run().stderr, /fetching|hash/);
  },
  180_000,
);
await step("teams and people as vmon admin names and prints them", async () => {
  const said = cli("admin", "create-team", "My Team!", "--max-vcpus", "2");
  const id = said.match(/^team {4}My Team! \((\w+)\)\nslug {4}my-team\napi key e2b_/)[1];
  const again = cli("admin", "create-team", "my team", "--if-missing");
  assert.equal(again, `team    My Team! (${id})\nslug    my-team`);
  const line = `${id}\tmy-team\tMy Team!\tsandboxes=100 builds=20 vcpus=2 memory_mb=8192 disk_mb=20480 hours=24`;
  assert.ok(cli("admin", "list-teams").split("\n").includes(line));
  const set = cli("admin", "set-limits", "my-team", "--max-length-hours", "3");
  assert.equal(set, line.replace("hours=24", "hours=3"));
  assert.match(cli("admin", "block", "my-team"), /\tBLOCKED$/);
  assert.match(cli("admin", "unblock", id), /hours=3$/);
  assert.match(cli("admin", "set-system", "my-team"), /\tSYSTEM$/);
  cli("admin", "unset-system", "my-team");
  const key = cli("admin", "create-api-key", "my-team", "--name", "second");
  assert.equal((await api("GET", "/sandboxes", { "X-API-KEY": key })).status, 200);
  const user = cli("admin", "create-user", "c@example.test", "--password", "long-enough-here");
  assert.match(user, /^user c@example\.test \(\w+\)$/);
  cli("admin", "add-member", "c@example.test", "my-team", "--default");
  assert.equal(
    cli("admin", "delete-team", "my-team"),
    `deleted team my-team (${id})\nkilled sandboxes=0 cancelled builds=0\n` +
      "removed templates=0 volumes=0 secrets=0 webhooks=0 api keys=2",
  );
  cli("user", "delete", "c@example.test");
});
await step("--json on the commands that print data", () => {
  const json = (...words) => JSON.parse(cli(...words, "--json"));
  const made = json("admin", "create-team", "printed");
  assert.equal(made.slug, "printed");
  assert.match(made.apiKey, /^e2b_/);
  const row = json("team", "list").find((t) => t.id === made.id);
  assert.deepEqual([row.vcpus, row.memory_mb, row.builds, row.blocked], [8, 8192, 20, false]);
  assert.equal(json("admin", "block", "printed").blocked, true);
  assert.equal(json("admin", "list-teams").length, json("team", "list").length);
  assert.match(json("team", "key", made.id, "k").key, /^e2b_/);
  assert.match(json("admin", "create-api-key", "printed").apiKey, /^e2b_/);
  const user = json("admin", "create-user", "j@example.test", "--password", "long-enough-here");
  const listed = json("user", "list").find((u) => u.id === user.id);
  assert.deepEqual(Object.keys(listed).sort(), ["email", "id", "teams"]);
  assert.match(json("key").key, /./);
  cli("volume", "create", "printed-volume");
  assert.ok(json("volume", "list").includes("printed-volume"));
  cli("volume", "remove", "printed-volume");
  const hook = json("webhook", "add", "https://example.test/hook");
  assert.match(hook.signatureSecret, /./);
  assert.equal(json("webhook", "list").find((h) => h.id === hook.id).signatureSecret, undefined);
  cli("webhook", "remove", hook.id);
  cli("user", "delete", "j@example.test");
  assert.equal(json("admin", "delete-team", "printed").apiKeys, 3);
});
await step("VMON_ settings are read where MICROVM_ ones are not set", () => {
  const asRoot = (...words) =>
    execFileSync("sudo", ["env", ...words], { encoding: "utf8", timeout: 25_000 }).trim();
  const home = `MICROVM_HOME=${process.env.MICROVM_HOME}`;
  const password = "VMON_ADMIN_PASSWORD=long-enough-here";
  asRoot(home, password, process.env.MICROVM_BIN, "user", "create", "v@example.test");
  cli("user", "delete", "v@example.test");
  const env = { PATH: process.env.PATH, VMON_HOME: "/tmp/mv-vmon-home" };
  execFileSync(process.env.MICROVM_BIN, ["volume", "create", "from-vmon-home"], { env });
  // Its folder, named by its ID, and the record of its name.
  assert.equal(readdirSync("/tmp/mv-vmon-home/volumes").length, 2);
});
await step("deleting a team ends what it had", async () => {
  const id = cli("team", "create", "gone");
  const key = { "X-API-KEY": cli("team", "key", id, "ci") };
  const made = await api("POST", "/sandboxes", key, { templateID: "base" });
  assert.equal(made.status, 201, made.text);
  // A team with something running is not deleted by accident, and is named.
  assert.throws(() => cli("team", "delete", "gone"), /has running or paused sandboxes/);
  cli("team", "delete", "gone", "--force");
  assert.equal((await api("GET", "/sandboxes", key)).status, 401);
  assert.doesNotMatch(cli("team", "list"), new RegExp(id));
  assert.throws(() => execSync(`sudo test -e ${process.env.MICROVM_HOME}/t/${id}`));
});
await step("the operator's teams, sandboxes and cluster, as vibemon writes them", async () => {
  const url = process.env.E2B_API_URL;
  const admin = { "X-Admin-Token": process.env.ADMIN_KEY, "Content-Type": "application/json" };
  const op = async (method, path, body) => {
    const r = await fetch(url + path, { method, headers: admin, body: JSON.stringify(body) });
    const text = await r.text();
    return { status: r.status, text, json: text ? JSON.parse(text) : null };
  };
  const id = cli("team", "create", "Deux Mots!");
  const key = { "X-API-KEY": cli("team", "key", id, "ci") };
  const made = await api("POST", "/sandboxes", key, { templateID: "base" });
  assert.equal(made.status, 201, made.text);
  const box = made.json.sandboxID;
  const mine = async () => (await op("GET", "/admin/teams")).json.find((t) => t.teamID === id);
  const shown = await mine();
  assert.deepEqual(
    [shown.name, shown.slug, shown.blocked, shown.system, shown.sandboxes],
    ["Deux Mots!", "deux-mots", false, false, { running: 1, paused: 0 }],
  );
  assert.deepEqual(Object.keys(shown.limits).sort(), [
    "maxConcurrentBuilds",
    "maxConcurrentSandboxes",
    "maxDiskMB",
    "maxLengthHours",
    "maxMemoryMB",
    "maxVcpus",
  ]);
  assert.ok(Date.parse(shown.createdAt) > 0);
  // Where there is one node, a sandbox may stay and has nowhere else to go.
  const move = (to) => op("POST", `/admin/sandboxes/${box}/migrate`, to);
  assert.deepEqual((await move({ nodeID: "local" })).json, {
    sandboxID: box,
    nodeID: "local",
    state: "running",
  });
  assert.equal((await move({})).status, 503);
  assert.equal((await op("POST", "/admin/sandboxes/nothing/migrate", {})).status, 404);
  const cluster = (await op("GET", "/admin/cluster")).json;
  const [member] = cluster.members;
  assert.deepEqual(
    [cluster.localID, member.state, member.roles, member.node.status],
    ["local", "alive", { node: true, driver: true }, "ready"],
  );
  assert.ok(member.node.sandboxes >= 1 && member.node.memoryMB > 0 && member.node.vcpusUsed >= 1);
  // A sample every five seconds, with the capacity and what was started.
  let samples = [];
  for (let i = 0; i < 30 && !samples.some((x) => x.sandboxes >= 1); i++) {
    await pause(500);
    samples = (await op("GET", "/admin/cluster")).json.history;
  }
  const sample = samples.at(-1);
  assert.ok(sample.nodes === 1 && sample.vcpus > 0 && sample.sandboxes >= 1);
  assert.ok(samples.reduce((n, x) => n + x.starts, 0) >= 1, JSON.stringify(samples.slice(-3)));
  // Without force, a team with something running stays, and is not blocked by the try.
  const kept = await op("DELETE", `/admin/teams/${id}`);
  assert.equal(kept.status, 409);
  assert.equal(
    kept.json.message,
    `team 'deux-mots' has running or paused sandboxes ${box}; force the delete to kill and cancel them`,
  );
  assert.equal((await mine()).blocked, false);
  // The operator makes and ends a team's keys, and does not list them there.
  const named = await op("POST", `/admin/teams/${id}/api-keys`, { name: "op" });
  assert.deepEqual([named.status, named.json.createdBy], [201, null]);
  assert.equal((await op("GET", `/admin/teams/${id}/api-keys`)).status, 404);
  assert.equal((await op("DELETE", `/admin/teams/${id}/api-keys/${named.json.id}`)).status, 204);
  const twice = await op("DELETE", `/admin/teams/${id}/api-keys/${named.json.id}`);
  assert.equal(twice.json.message, `API key '${named.json.id}' not found`);
  const ended = await op("DELETE", `/admin/teams/${id}?force=true`);
  assert.deepEqual(ended.json, {
    teamID: id,
    slug: "deux-mots",
    killedSandboxes: 1,
    cancelledBuilds: 0,
    templates: 0,
    volumes: 0,
    secrets: 0,
    webhooks: 0,
    apiKeys: 1,
  });
});
await step("header rules over HTTPS, and only for their hosts", async () => {
  const ruled = await Sandbox.create("base", {
    timeoutMs: 60_000,
    network: {
      rules: { "postman-echo.com": [{ transform: { headers: { "x-token": "made-up" } } }] },
    },
  });
  const run = async (cmd) => (await ruled.commands.run(cmd)).stdout;
  const echoed = JSON.parse(await run("curl -sS -m 30 https://postman-echo.com/headers"));
  assert.equal(echoed.headers["x-token"], "made-up");
  const issuer = (host) =>
    run(`curl -sSv -m 30 -o /dev/null https://${host} 2>&1 | grep -i ' issuer:'`);
  assert.match(await issuer("postman-echo.com"), /microvm sandbox/);
  assert.doesNotMatch(await issuer("example.com"), /microvm sandbox/);
  // Python checks it too, with the CAs the system trusts.
  const py = `python3 -c 'import urllib.request as u;print(u.urlopen(u.Request("https://postman-echo.com/get",headers={"User-Agent":"curl/8"})).status)'`;
  assert.equal(await run(`${py} 2>&1 | tail -1`), "200\n");
  await ruled.kill();
});
await step("a port of a sandbox that speaks TLS", async () => {
  const sandbox = await Sandbox.create("base", {
    timeoutMs: 60_000,
    network: { httpsPorts: [8443] },
  });
  await sandbox.commands.run(
    "cd /tmp && openssl req -x509 -newkey rsa:2048 -nodes -subj /CN=in -days 1 -keyout k.pem -out c.pem",
  );
  await sandbox.files.write(
    "/tmp/tls.js",
    `const fs = require("fs");
require("https")
  .createServer({ key: fs.readFileSync("/tmp/k.pem"), cert: fs.readFileSync("/tmp/c.pem") }, (q, s) =>
    q.pipe(s.writeHead(200, { "x-over": "tls" })),
  )
  .listen(8443);`,
  );
  await sandbox.commands.run(`${process.execPath} /tmp/tls.js`, { background: true });
  await pause(700);
  const at = `/sandboxes/${sandbox.sandboxId}/ports/8443/`;
  const r = await api("POST", at, user, "sent over TLS");
  assert.equal(r.status, 200, r.text);
  assert.equal(r.text, "sent over TLS");
  assert.equal(r.headers.get("x-over"), "tls");
  const bad = await api("POST", "/sandboxes", user, {
    templateID: "base",
    network: { httpsPorts: [49983] },
  });
  assert.equal(bad.status, 400);
  await sandbox.kill();
});
await step("public templates, and a system team's bare names", async () => {
  const one = cli("team", "create", "makers");
  const maker = { "X-API-KEY": cli("team", "key", one, "ci") };
  const user2 = { "X-API-KEY": cli("team", "key", cli("team", "create", "users"), "ci") };
  const made = await api("POST", "/v3/templates", maker, { name: "shared" });
  const at = `/templates/shared/builds/${made.json.buildID}`;
  await api("POST", `/v2${at}`, maker, { fromImage: "base", steps: [] });
  for (let i = 0; i < 50; i++) {
    if ((await api("GET", `${at}/status`, maker)).json.status === "ready") break;
    await pause(200);
  }
  const start = async (templateID) => {
    const r = await api("POST", "/sandboxes", user2, { templateID, timeout: 30 });
    if (r.status === 201) await api("DELETE", `/sandboxes/${r.json.sandboxID}`, user2);
    return r.status;
  };
  // Private: no other team starts from it, by either name.
  assert.equal(await start("shared"), 404);
  assert.equal(await start("makers/shared"), 404);
  await api("PATCH", "/templates/shared", maker, { public: true });
  assert.equal(await start("shared"), 404);
  assert.equal(await start("makers/shared"), 201);
  cli("team", "set-system", one);
  assert.equal(await start("shared"), 201);
  cli("team", "unset-system", one);
  assert.equal(await start("shared"), 404);
});
// The server is started again with other settings.
const restart = async (env, words = "") => {
  execSync("sudo pkill -f '[m]icrovm serve'; sudo pkill -f '[t]ls.py front'; true");
  await pause(500);
  execSync(
    `sudo env MICROVM_HOME=${process.env.MICROVM_HOME} MV_GUEST=${process.env.MV_GUEST} MICROVM_KERNEL=/bin/true MV_CPUS=/tmp/cpus MV_INIT=/tmp/fake-init MV_BUILD_SECONDS=60 ${env} ${process.env.MICROVM_BIN} serve --port ${new URL(url).port} ${words} >>/tmp/serve.log 2>&1 &`,
  );
  for (let i = 0; i < 50; i++) {
    if (await fetch(`${url}/health`).catch(() => null)) return;
    await pause(100);
  }
  throw new Error("the server did not start");
};

const build = async (name, steps, more = {}) => {
  const { json } = await api("POST", "/v3/templates", user, { name });
  const at = `/templates/${name}/builds/${json.buildID}`;
  const r = await api("POST", `/v2${at}`, user, { fromImage: "base", steps, ...more });
  assert.equal(r.status, 202, r.text);
  return at;
};
// A stand-in shares /etc with the other guests. Cancelling during account
// setup can leave passwd locked for all subsequent builds. Wait for RUN.
async function waitForBuild(at, key, ready, timeout) {
  const signal = AbortSignal.timeout(timeout);
  while (!signal.aborted) {
    const { status, json, text } = await api("GET", `${at}/status`, key, undefined, signal);
    assert.equal(status, 200, text);
    if (ready(json)) return json;
    await pause(100);
  }
  assert.fail(`Timed out waiting for ${at}`);
}

function waitForSleep(at, key) {
  return waitForBuild(
    at,
    key,
    (state) => {
      assert.equal(state.status, "building", JSON.stringify(state.reason));
      return state.logEntries.some(({ message }) => /RUN .*sleep \d+/.test(message));
    },
    10_000,
  );
}

function ends(at, key = user, timeout = 25_000) {
  return waitForBuild(at, key, ({ status }) => status === "ready" || status === "error", timeout);
}

await step("TLS with a wildcard certificate in front of the server", async () => {
  execSync(
    "openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj /CN=vm.test -addext 'subjectAltName=DNS:vm.test,DNS:*.vm.test' -keyout /tmp/front.key -out /tmp/front.pem 2>/dev/null",
  );
  await restart(
    "MICROVM_LOG=info",
    "--domain vm.test --tls-listen 127.0.0.1:5443 --tls-cert /tmp/front.pem --tls-key /tmp/front.key",
  );
  await pause(500);
  const curl = (host, path, more = "") =>
    execSync(
      `curl -sS -m 10 --cacert /tmp/front.pem --resolve ${host}:5443:127.0.0.1 ${more} -w ' %{http_code}' https://${host}:5443${path}`,
      { encoding: "utf8" },
    );
  const keyed = `-H 'X-API-KEY: ${user["X-API-KEY"]}'`;
  assert.match(curl("api.vm.test", "/sandboxes", keyed), /sandboxID.* 200$/);
  const inside = `${box.sandboxId}`;
  assert.match(curl(`49983-${inside}.vm.test`, "/health"), / 204$/);
  assert.match(
    curl("api.vm.test", "/sandboxes", `${keyed} -H 'Origin: https://api.vm.test:5443'`),
    / 200$/,
  );
  assert.match(
    curl("api.vm.test", "/sandboxes", `${keyed} -H 'Origin: https://evil.test'`),
    / 403$/,
  );
  // HTTP/2 when it is asked for, and HTTP/1.1 as before.
  const at = "--cacert /tmp/front.pem --resolve api.vm.test:5443:127.0.0.1";
  const bare = (more) =>
    execSync(
      `curl -sS -m 10 ${more} ${at} ${keyed} -o /dev/null -w '%{http_version}' https://api.vm.test:5443/sandboxes`,
      { encoding: "utf8" },
    );
  assert.equal(bare("--http2"), "2");
  assert.equal(bare("--http1.1"), "1.1");
  // Streams that run at once on one connection.
  const urls = "-o /dev/null https://api.vm.test:5443/sandboxes ".repeat(8);
  const many = execSync(
    `curl -sS -m 20 --http2 --parallel ${at} ${keyed} -w '%{http_version} %{http_code} %{num_connects}\\n' ${urls}`,
    { encoding: "utf8" },
  );
  assert.equal(many.match(/^2 200 /gm)?.length, 8, many);
  assert.equal(many.match(/^2 200 1$/gm)?.length, 1, many);
  // A body and an answer far beyond the first window of either side.
  const sent = randomBytes(3_000_000);
  writeFileSync("/tmp/h2-up", sent);
  const files = `49983-${inside}.vm.test`;
  assert.match(
    curl(files, "/files?path=/tmp/h2", `${keyed} --http2 -F file=@/tmp/h2-up -o /dev/null`),
    / 200$/,
  );
  curl(files, "/files?path=/tmp/h2", `${keyed} --http2 -o /tmp/h2-down`);
  assert.ok(readFileSync("/tmp/h2-down").equals(sent));
  const posted = curl(
    "api.vm.test",
    "/sandboxes",
    `${keyed} --http2 -H 'Content-Type: application/json' -d '{"templateID":"base","timeout":30}'`,
  );
  assert.match(posted, /sandboxID.* 201$/);
  await api("DELETE", `/sandboxes/${JSON.parse(posted.slice(0, -4)).sandboxID}`, user);
  const said = execSync("sudo cat /tmp/serve.log", { encoding: "utf8" });
  assert.match(said, /GET \/sandboxes 200 \d+ms/);
  assert.doesNotMatch(said, /Traceback|no libnghttp2/);
});
await step("one build and one start at a time, and lines of JSON", async () => {
  await restart(
    "MV_START_MS=900 MICROVM_MAX_BUILDS=1 MICROVM_LOG=info MICROVM_LOG_JSON=1",
    "--boot-concurrency 1",
  );
  const before = Date.now();
  const made = await Promise.all(
    [1, 2, 3].map(() => api("POST", "/sandboxes", user, { templateID: "base", timeout: 30 })),
  );
  assert.deepEqual(
    made.map((r) => r.status),
    [201, 201, 201],
  );
  assert.ok(Date.now() - before >= 2700, `${Date.now() - before}`);
  for (const r of made) await api("DELETE", `/sandboxes/${r.json.sandboxID}`);
  // Over the limit, a build waits its turn: it is told to be building, and its
  // steps start when the one before is done.
  const run = (command) => ({ type: "RUN", args: [command] });
  const first = await build("first", [run("sleep 4")]);
  const second = await build("second", [run("echo waited")]);
  await pause(2000);
  assert.equal((await api("GET", `${second}/status`)).json.status, "building");
  const ran = async (at) => JSON.stringify((await api("GET", `${at}/logs`)).json.logs);
  assert.match(await ran(first), /sleep 4/);
  assert.doesNotMatch(await ran(second), /echo waited/);
  assert.equal((await ends(second)).status, "ready");
  assert.equal((await api("GET", `${first}/status`)).json.status, "ready");
  const said = execSync("sudo cat /tmp/serve.log", { encoding: "utf8" });
  assert.match(said, /\{"time":"[^"]+","method":"POST","path":"\/sandboxes","status":201,/);
  await restart("");
});
// Asks the control socket of a sandbox, one JSON line each way.
const control = (id, ...requests) =>
  execSync(
    `sudo python3 -c 'import socket,sys
s = socket.socket(socket.AF_UNIX)
s.connect(sys.argv[1])
f = s.makefile("rw")
for line in sys.argv[2:]:
    f.write(line + chr(10))
    f.flush()
    print(f.readline(), end="")
' ${process.env.MICROVM_HOME}/machines/${id}/ctl ${requests.map((r) => `'${r}'`).join(" ")}`,
    { encoding: "utf8" },
  )
    .trim()
    .split("\n")
    .map((line) => JSON.parse(line));

await step("the control socket, and an owner's lease", async () => {
  const one = await Sandbox.create("base", { timeoutMs: 60_000 });
  const ask = (id, method, params) => JSON.stringify({ id, method, params });
  const [ping, info, metrics, extended, odd, bad] = control(
    one.sandboxId,
    ask(1, "ping"),
    ask(2, "info"),
    ask(3, "metrics"),
    ask(4, "extend", { secs: 600 }),
    ask(5, "halt_and_catch_fire"),
    ask(6, "extend", { secs: 0 }),
  );
  assert.deepEqual(ping, { id: 1, ok: true, result: {} });
  assert.equal(info.result.state, "running");
  assert.ok(info.result.cpus >= 1 && info.result.mem_mib >= 128 && info.result.uptime_ms >= 0);
  assert.ok(metrics.result.memTotal > 0, JSON.stringify(metrics));
  assert.ok(extended.result.deadline_unix - Date.now() / 1000 > 590);
  assert.equal(odd.error.code, "unknown_method");
  assert.equal(bad.error.code, "bad_request");
  const [snapped] = control(one.sandboxId, ask(7, "snapshot", { name: "from-control" }));
  assert.deepEqual(snapped, { id: 7, ok: true, result: {} });
  cli("forget", "from-control");
  await one.commands.run("echo on-disk >/var/tmp/marker");
  const [kept] = control(one.sandboxId, ask(11, "disk_snapshot", { name: "disk-from-control" }));
  assert.deepEqual(kept, { id: 11, ok: true, result: {} });
  const images = cli("images", "--json");
  assert.ok(images.includes("disk-from-control"), images);
  cli("images", "--remove", "disk-from-control");
  const [ruled, unruly] = control(
    one.sandboxId,
    ask(12, "set_net_policy", { policy: { denyOut: ["0.0.0.0/0"], allowOut: ["192.0.2.1"] } }),
    ask(13, "set_net_policy", { policy: "open" }),
  );
  assert.deepEqual(ruled, { id: 12, ok: true, result: {} });
  assert.equal(unruly.error.code, "bad_request");
  const shown = await api("GET", `/sandboxes/${one.sandboxId}`, user);
  assert.deepEqual(shown.json.network.denyOut, ["0.0.0.0/0"]);
  assert.deepEqual(shown.json.network.allowOut, ["192.0.2.1/32"]);
  const [paused] = control(one.sandboxId, ask(8, "pause"));
  assert.equal(paused.ok, true);
  assert.equal((await api("GET", `/sandboxes/${one.sandboxId}`, user)).json.state, "paused");
  await api("POST", `/sandboxes/${one.sandboxId}/resume`, user, { timeout: 60 });
  // Re-armed, it stays; left alone, it ends.
  const [armed] = control(one.sandboxId, ask(9, "rearm_owner_lease", { secs: 3 }));
  assert.equal(armed.ok, true);
  await pause(1500);
  cli("lease", one.sandboxId, "3");
  await pause(2000);
  assert.equal((await api("GET", `/sandboxes/${one.sandboxId}`, user)).status, 200);
  await pause(2500);
  assert.equal((await api("GET", `/sandboxes/${one.sandboxId}`, user)).status, 404);
  const two = await Sandbox.create("base", { timeoutMs: 60_000 });
  const [quit] = control(two.sandboxId, ask(10, "quit"));
  assert.equal(quit.ok, true);
  assert.equal((await api("GET", `/sandboxes/${two.sandboxId}`, user)).status, 404);
});
await step("writes to the disk held back, and let go", async () => {
  // The box has no tool to make a disk of the test's own, so it is the box's own
  // that is held back, for a moment in which nothing here needs to write to it.
  await restart("MV_FREEZE=/");
  const one = await Sandbox.create("base", { timeoutMs: 60_000 });
  const inside = {
    "X-Access-Token": one.envdAccessToken,
    "E2b-Sandbox-Id": one.sandboxId,
    "E2b-Sandbox-Port": "49983",
  };
  let written = false;
  let late;
  assert.equal((await api("POST", ...own("/fsfreeze", inside))).status, 204);
  try {
    late = writeFile("/var/tmp/late", "x").then(() => (written = true));
    await pause(1500);
    assert.equal(written, false);
  } finally {
    assert.equal((await api("POST", ...own("/fsthaw", inside))).status, 204);
  }
  await late;
  assert.equal(written, true);
  await one.kill();
  await restart("");
});
await step("secrets, rules and variables are sealed on the disk", async () => {
  const hooked = await api("POST", "/events/webhooks", user, {
    name: "sealed",
    url: "http://127.0.0.1:9/hook",
    signatureSecret: "webhook-secret-in-the-clear",
    events: ["sandbox.lifecycle.killed"],
  });
  assert.equal(hooked.status, 201, hooked.text);
  const onDisk = String(execSync(`sudo cat ${process.env.MICROVM_HOME}/webhooks.json`));
  assert.ok(!onDisk.includes("webhook-secret-in-the-clear"), onDisk);
  await api("DELETE", `/events/webhooks/${hooked.json.id}`, user);
  await Secret.create("kept", "very-secret-value");
  const one = await Sandbox.create("base", {
    envs: { API_KEY: "very-secret-variable" },
    network: {
      rules: { "example.com": [{ transform: { headers: { "X-Key": "very-secret-header" } } }] },
    },
  });
  assert.equal((await one.commands.run("echo $API_KEY")).stdout, "very-secret-variable\n");
  const found = execSync(
    `sudo sh -c 'grep -rl very-secret ${process.env.MICROVM_HOME} --include=*.json || true'`,
    { encoding: "utf8" },
  );
  assert.equal(found, "");
  const key = execSync(`sudo stat -c '%a %s' ${process.env.MICROVM_HOME}/secret-key`, {
    encoding: "utf8",
  });
  assert.equal(key, "600 64\n");
  await one.kill();
  await Secret.destroy("kept");
});
await step("lists and single things", async () => {
  const most = await api("GET", "/teams/local/metrics/max?metric=concurrent_sandboxes");
  assert.ok(most.json.value >= 1, most.text);
  const kept = await api("POST", "/volumes", user, { name: "kept" });
  assert.equal(kept.status, 201);
  assert.equal((await api("GET", "/volumes")).json[0].name, "kept");
  assert.equal((await api("GET", `/volumes/${kept.json.volumeID}`)).json.name, "kept");
  assert.equal((await api("DELETE", `/volumes/${kept.json.volumeID}`)).status, 204);
  const events = await api("GET", "/events/sandboxes?limit=100");
  assert.ok(
    events.json.some((e) => e.sandboxId === box.sandboxId),
    events.text,
  );
  const node = (await api("GET", "/nodes/local", admin)).json;
  assert.equal(node.nodeID, "local");
  const mine = node.sandboxes.find((x) => x.sandboxId === box.sandboxId);
  assert.deepEqual(Object.keys(mine), [
    ..."sandboxId teamId templateId buildId state vcpus memoryMb diskMb".split(" "),
    ..."startedAtMs endAtMs envdVersion".split(" "),
  ]);
  assert.ok(mine.state === "running" && mine.endAtMs > mine.startedAtMs, JSON.stringify(mine));
  assert.ok(node.metrics.allocatedCPU >= mine.vcpus && mine.vcpus > 0);
  assert.ok(node.metrics.allocatedMemoryBytes >= mine.memoryMb * 1024 ** 2 && mine.memoryMb > 0);
  assert.match(mine.buildId, /^[0-9a-f-]{36}$/);
  assert.ok(Array.isArray(node.cachedBuilds), JSON.stringify(node));
  const listed = (await api("GET", "/nodes", admin)).json[0];
  assert.deepEqual([listed.sandboxes, listed.cachedBuilds], [undefined, undefined]);
  assert.equal(listed.metrics.allocatedCPU, node.metrics.allocatedCPU);
  assert.equal(listed.metrics.allocatedMemoryBytes, node.metrics.allocatedMemoryBytes);
  const cluster = await api("GET", "/admin/cluster", admin);
  assert.equal(cluster.json.members[0].id, "local", cluster.text);
});

await step(
  "a sandbox's times, states and names are E2B's",
  async () => {
    const no = async (status, message, method, path, body, headers = user) => {
      const r = await api(method, path, headers, body);
      const said = [r.status, r.json?.message];
      assert.deepEqual(said, [status, message], `${method} ${path}: ${r.text}`);
    };
    const base = { templateID: "base" };
    const post = async (path, body, status = 201) => {
      const r = await api("POST", path, user, body);
      assert.equal(r.status, status, `${path}: ${r.text}`);
      return r.json;
    };
    const detail = async (id) => (await api("GET", `/sandboxes/${id}`)).json;
    const left = async (id) => (Date.parse((await detail(id)).endAt) - Date.now()) / 1000;
    const within = (n, low, high) => assert.ok(n > low && n <= high, `${n}`);
    // The first form of the API gives 15 s, the second 300 s.
    const short = (await post("/sandboxes", base)).sandboxID;
    within(await left(short), 5, 16);
    const id = (await post("/v2/sandboxes", { ...base, metadata: { "a=b": "c" } })).sandboxID;
    within(await left(id), 280, 301);
    assert.deepEqual((await detail(id)).metadata, { "a=b": "c" });
    const long = "Timeout cannot be greater than 24 hours";
    await no(400, long, "POST", "/sandboxes", { ...base, timeout: 86401 });
    await no(400, "Timeout must be greater than 0", "POST", "/sandboxes", { ...base, timeout: -1 });
    const iam = "Sandbox workload identity (iam) is not supported by this deployment";
    await no(400, iam, "POST", "/sandboxes", { ...base, iam: { tokens: { a: {} } } });
    const only = "autoPauseMemory can only be set when autoPause is enabled";
    await no(400, only, "POST", "/sandboxes", { ...base, autoPauseMemory: false });
    const both = "autoPauseMemory=false cannot be combined with autoResume";
    const flags = { autoPause: true, autoPauseMemory: false, autoResume: { enabled: true } };
    await no(400, both, "POST", "/sandboxes", { ...base, ...flags });
    const missing = "template 'none-such' not found";
    await no(404, missing, "POST", "/sandboxes", { templateID: "none-such" });
    // A template's size is checked as vibemon checks it.
    for (const [message, size] of [
      ["CPU count must be at least 1", { cpuCount: 0 }],
      ["CPU count must be 1 or an even number", { cpuCount: 3 }],
      ["CPU count exceeds team limits (8)", { cpuCount: 16 }],
      ["Memory must be at least 128 MiB", { memoryMB: 64 }],
      ["Memory must be divisible by 2", { memoryMB: 129 }],
      ["Memory exceeds team limits (8192 MiB)", { memoryMB: 16_384 }],
      ["Minimum free disk exceeds team limits (20480 MiB)", { minFreeDiskMB: 30_000 }],
    ]) {
      await no(400, message, "POST", "/v3/templates", { name: "sized", ...size });
    }
    // Names: E2B's older clients add the client's; others are no name at all.
    assert.equal((await detail(`${id}-6532622b`)).sandboxID, id);
    await no(400, "Invalid sandbox ID", "GET", "/sandboxes/no.name");
    // A lifetime may be set shorter or longer; refreshing only makes it longer.
    const at = `/sandboxes/${id}`;
    await post(`${at}/timeout`, { timeout: 100 }, 204);
    within(await left(id), 90, 101);
    await post(`${at}/refreshes`, { duration: 10 }, 204);
    within(await left(id), 85, 101);
    await post(`${at}/refreshes`, { duration: 200 }, 204);
    within(await left(id), 190, 201);
    const range = "Duration must be between 0 and 3600 seconds";
    await no(400, range, "POST", `${at}/refreshes`, { duration: 3601 });
    await no(400, range, "POST", `${at}/refreshes`, { duration: -1 });
    await no(400, "timeout is required", "POST", `${at}/connect`, {});
    await post(`${at}/connect`, { timeout: 0 }, 200);
    within(await left(id), 180, 201);
    await post(`/v2/sandboxes/${id}/connect`, {}, 200);
    within(await left(id), 280, 301);
    await no(409, `Sandbox ${id} is already running`, "POST", `${at}/resume`, {});
    await no(400, "count must be between 1 and 100", "POST", `${at}/fork`, { count: 101 });
    const fewer = "count must be lower than the team's concurrent sandbox limit (100)";
    await no(400, fewer, "POST", `${at}/fork`, { count: 100 });
    // What a paused one refuses.
    await post(`${at}/pause`, {}, 204);
    const paused = `Error pausing sandbox - sandbox '${id}' is already paused`;
    await no(409, paused, "POST", `${at}/pause`, {});
    const asleep = `Sandbox "${id}" is in paused state`;
    await no(409, asleep, "POST", `${at}/refreshes`, {});
    await no(409, asleep, "POST", `${at}/snapshots`, {});
    const gone = `Sandbox "${id}" doesn't exist or you don't have access to it`;
    await no(404, gone, "POST", `${at}/timeout`, { timeout: 5 });
    // The first list has those that run; the second says how many do.
    const running = (await api("GET", "/sandboxes")).json.map((s) => s.sandboxID);
    assert.ok(!running.includes(id), `${running}`);
    const listed = await api("GET", "/v2/sandboxes?state=running&state=paused");
    assert.ok(
      listed.json.some((s) => s.sandboxID === id),
      listed.text,
    );
    const total = listed.json.filter((s) => s.state === "running").length;
    assert.equal(listed.headers.get("x-total-running"), String(total));
    const soon = new Date(Date.now() + 60_000).toISOString();
    assert.deepEqual((await api("GET", `/v2/sandboxes?startedAfter=${soon}`)).json, []);
    assert.deepEqual((await api("GET", "/v2/sandboxes?template=none-such")).json, []);
    await post(`${at}/resume`, {});
    within(await left(id), 5, 16);
    // A key that was claimed: at once again, another request, and one that was lost.
    const keyed = (body) =>
      api("POST", "/v2/sandboxes", { ...user, "Idempotency-Key": "race1" }, body);
    const mine = [];
    for (const r of await Promise.all([keyed(base), keyed(base)])) {
      if (r.status === 201) mine.push(r.json.sandboxID);
      if (r.status !== 201) assert.equal(r.json.error_code, "idempotency_in_progress", r.text);
    }
    const other = await keyed({ ...base, timeout: 77 });
    assert.equal(other.json.error_code, "idempotency_request_mismatch", other.text);
    const name = createHash("sha256").update("race1").digest("hex");
    const file = `${process.env.MICROVM_HOME}/idem-${name}`;
    const lose = `sed -i 's/ .*/ -/' ${file} && touch -d '11 minutes ago' ${file}`;
    execFileSync("sudo", ["sh", "-c", lose]);
    const lost = await keyed(base);
    assert.deepEqual([lost.status, lost.json.error_code], [422, "idempotency_outcome_unknown"]);
    for (const one of [short, id, ...mine]) await api("DELETE", `/sandboxes/${one}`);
  },
  90_000,
);

await step(
  "without its memory a pause keeps the disk, and traffic gives 300 s again",
  async () => {
    const made = await api("POST", "/sandboxes", user, {
      templateID: "base",
      timeout: 4,
      autoPause: true,
      autoPauseMemory: false,
    });
    assert.equal(made.status, 201, made.text);
    const id = made.json.sandboxID;
    const kept = await Sandbox.connect(id, { timeoutMs: 4_000 });
    await kept.files.write("kept", "still here");
    const detail = async (one) => (await api("GET", `/sandboxes/${one}`)).json;
    for (let i = 0; (await detail(id)).state !== "paused"; i++) {
      assert.ok(i < 100, "it was not paused");
      await pause(200);
    }
    assert.equal((await detail(id)).lifecycle.onTimeout, "pause");
    const back = await Sandbox.connect(id);
    assert.equal(await back.files.read("kept"), "still here");
    await back.kill();
    const woken = await Sandbox.create("base", {
      timeoutMs: 20_000,
      lifecycle: { onTimeout: "pause", autoResume: true },
    });
    await api("POST", `/sandboxes/${woken.sandboxId}/pause`, user, {});
    await woken.files.list("/");
    const left = (Date.parse((await detail(woken.sandboxId)).endAt) - Date.now()) / 1000;
    assert.ok(left > 280 && left <= 301, `${left}`);
    await woken.kill();
  },
  60_000,
);

await step(
  "sandbox endpoints answer as vibemon's do",
  async () => {
    const no = async (status, message, method, path, headers = user, body) => {
      const r = await api(method, path, headers, body);
      assert.deepEqual(
        [r.status, r.json?.message],
        [status, message],
        `${method} ${path}: ${r.text}`,
      );
    };
    // Who asks.
    await no(401, "authorization header is missing", "GET", "/sandboxes", {});
    await no(
      401,
      'API key is malformed: expected the "e2b_" prefix, visit https://docs.e2b.dev/api-key for more information',
      "GET",
      "/sandboxes",
      { "X-API-KEY": "nope" },
    );
    const invalid =
      "Invalid API key, please visit https://docs.e2b.dev/api-key for more information.";
    await no(401, `${invalid}\nInvalid API key format`, "GET", "/sandboxes", {
      "X-API-KEY": "e2b_short",
    });
    await no(401, `${invalid}\nCannot get the team for the given API key`, "GET", "/sandboxes", {
      "X-API-KEY": `e2b_${"0".repeat(40)}`,
    });
    await no(401, "Invalid or expired access token", "GET", "/sandboxes", {
      Authorization: "Bearer x.y.z",
    });
    await no(401, "Invalid admin token", "GET", "/admin/sandboxes", { "X-Admin-Token": "x" });
    await no(401, "authorization header is missing", "GET", "/nodes", {});
    const bad = await api("POST", "/sandboxes", user, "{");
    assert.ok(bad.status === 400 && bad.json.message.startsWith("validation error: "), bad.text);
    // A sandbox as it is made, shown and listed.
    const made = await api("POST", "/v2/sandboxes", user, {
      templateID: "base",
      metadata: { "a b": "c&d" },
      network: { allowPublicTraffic: true, maskRequestHost: "localhost:${PORT}" },
    });
    assert.equal(made.status, 201, made.text);
    const id = made.json.sandboxID;
    assert.equal(made.json.clientID, "6532622b");
    assert.ok(!("trafficAccessToken" in made.json), "a public one needs no traffic token");
    const detail = (await api("GET", `/sandboxes/${id}-6532622b`)).json;
    assert.equal(detail.sandboxID, id);
    assert.equal(detail.allowInternetAccess, null);
    assert.equal(detail.network.allowPublicTraffic, true);
    assert.equal(detail.network.maskRequestHost, "localhost:${PORT}");
    const left = (Date.parse(detail.endAt) - Date.now()) / 1000;
    assert.ok(left > 280 && left <= 301, `${left}`);
    // E2B's clients escape the filter twice; a list tells less than one sandbox does.
    const twice = (text) => encodeURIComponent(encodeURIComponent(text));
    const once = `${twice("a b")}=${twice("c&d")}`;
    for (const path of ["/v2/sandboxes", "/sandboxes"]) {
      const found = (await api("GET", `${path}?metadata=${encodeURIComponent(once)}`)).json;
      assert.deepEqual(
        found.map((s) => s.sandboxID),
        [id],
      );
      for (const hidden of ["envdAccessToken", "network", "lifecycle", "domain", "teamID"])
        assert.ok(!(hidden in found[0]), `${path} tells ${hidden}`);
    }
    await no(400, "Invalid metadata filter", "GET", "/v2/sandboxes?metadata=k%3D%25zz");
    // The older list has the metadata filter alone.
    const older = await api("GET", "/sandboxes?state=asleep&template=none");
    assert.ok(
      older.json.some((s) => s.sandboxID === id),
      older.text,
    );
    await no(400, "limit must be an integer", "GET", "/v2/sandboxes?limit=ten");
    await no(400, "Invalid startedAfter: expected RFC 3339", "GET", "/v2/sandboxes?startedAfter=x");
    const at = `/sandboxes/${id}`;
    await no(400, "start must be an integer", "GET", `${at}/metrics?start=x`);
    await no(400, "end must be >= 0", "GET", `${at}/metrics?end=-1`);
    await no(400, "limit must be an integer", "GET", `${at}/logs?limit=x`);
    await no(400, "cursor must be >= 0", "GET", `/v2${at}/logs?cursor=-1`);
    await no(400, "limit must be between 0 and 1000", "GET", `/v2${at}/logs?limit=1001`);
    assert.deepEqual((await api("GET", `${at}/logs?limit=-1&start=-5`)).json.logs, []);
    const many = Array.from({ length: 101 }, (_, i) => `s${i}`).join(",");
    await no(
      400,
      "at most 100 sandbox IDs are allowed",
      "GET",
      `/sandboxes/metrics?sandbox_ids=${many}`,
    );
    // E2B's sizes of header rules.
    const rules = (rules) => ({ templateID: "base", network: { rules } });
    const domains = Object.fromEntries(Array.from({ length: 11 }, (_, i) => [`d${i}.test`, []]));
    await no(
      400,
      "network rules may target at most 10 domains",
      "POST",
      "/sandboxes",
      user,
      rules(domains),
    );
    await no(
      400,
      "at most 1 rule per domain is allowed (a.test)",
      "POST",
      "/sandboxes",
      user,
      rules({ "a.test": [{}, {}] }),
    );
    const headers = Object.fromEntries(Array.from({ length: 21 }, (_, i) => [`x-${i}`, "v"]));
    await no(
      400,
      "a rule may set at most 20 headers",
      "POST",
      "/sandboxes",
      user,
      rules({ "a.test": [{ transform: { headers } }] }),
    );
    // Each of the other sizes, one over.
    const set = (headers) => rules({ "a.test": [{ transform: { headers } }] });
    for (const [said, body] of [
      ["network rule domain must be 1..=128 characters", rules({ ["d".repeat(129)]: [] })],
      ['invalid header name "' + "n".repeat(65) + '"', set({ ["n".repeat(65)]: "v" })],
      ["header x-long value exceeds 2048 characters", set({ "x-long": "v".repeat(2049) })],
      [
        "httpsPorts may list at most 128 ports",
        {
          templateID: "base",
          network: { httpsPorts: Array.from({ length: 129 }, (_, i) => i + 1) },
        },
      ],
    ]) {
      await no(400, said, "POST", "/sandboxes", user, body);
    }
    // A repeat gets the first answer, also once that sandbox has ended.
    const key = { ...user, "Idempotency-Key": "again1" };
    const first = await api("POST", "/v2/sandboxes", key, { templateID: "base" });
    await api("DELETE", `/sandboxes/${first.json.sandboxID}`);
    const second = await api("POST", "/v2/sandboxes", key, { templateID: "base" });
    assert.deepEqual([second.status, second.json], [201, first.json]);
    // The operator's view.
    const listed = (await api("GET", `/admin/sandboxes?id=${id}`, admin)).json;
    assert.deepEqual(
      [listed.length, listed[0].teamID, listed[0].nodeID, listed[0].gpus],
      [1, "local", "local", 0],
    );
    assert.deepEqual((await api("GET", `/admin/sandboxes/${id}`, admin)).json, {
      sandboxID: id,
      teamID: "local",
      state: "running",
    });
    await no(404, "team 'nobody' not found", "POST", "/admin/teams/nobody/sandboxes/kill", admin);
    await api("POST", `${at}/pause`, user, {});
    const paused = (await api("GET", at)).json;
    assert.ok(paused.state === "paused" && !("domain" in paused) && !("volumeMounts" in paused));
    await api("DELETE", at);
    // Killed, it is still known to the operator for a week, and then no more.
    const known = () => api("GET", `/admin/sandboxes/${id}`, admin);
    assert.deepEqual((await known()).json, { sandboxID: id, teamID: "local", state: "killed" });
    assert.equal((await api("GET", at)).status, 404);
    const record = `${process.env.MICROVM_HOME}/killed/${id}`;
    const weekAndMore = Math.floor(Date.now() / 1000) - 8 * 86_400;
    execSync(`echo ${weekAndMore} | sudo tee ${record} >/dev/null`);
    assert.equal((await known()).status, 404);
    // The next one that is killed takes the old record with it.
    const next = (await api("POST", "/sandboxes", user, { templateID: "base" })).json.sandboxID;
    await api("DELETE", `/sandboxes/${next}`);
    assert.throws(() => execSync(`sudo test -e ${record}`));
  },
  90_000,
);

await step("what E2B refuses, is refused in its words", async () => {
  const no = async (status, message, method, path, headers = user, body) => {
    const r = await api(method, path, headers, body);
    assert.deepEqual(
      [r.status, r.json?.message],
      [status, message],
      `${method} ${path}: ${r.text}`,
    );
  };
  const one = await Sandbox.create("base", { metadata: { kind: "listed", n: "1" } });
  const two = await Sandbox.create("base", { metadata: { kind: "listed", n: "2" } });
  const list = async (query) => {
    const r = await api("GET", `/v2/sandboxes?metadata=kind%3Dlisted${query}`);
    assert.equal(r.status, 200, r.text);
    return { ids: r.json.map((s) => s.sandboxID), next: r.headers.get("x-next-token") };
  };
  // Newest first, unless asked for the other way, and in parts.
  const both = (await list("")).ids;
  assert.deepEqual((await list("&order=asc")).ids, both.toReversed());
  assert.deepEqual([...both].sort(), [one.sandboxId, two.sandboxId].sort());
  for (const order of ["", "&order=asc"]) {
    const all = (await list(order)).ids;
    const first = await list(`${order}&limit=1`);
    const second = await list(`${order}&limit=1&nextToken=${encodeURIComponent(first.next)}`);
    assert.deepEqual([...first.ids, ...second.ids, second.next], [...all, null]);
  }
  // The operator's list is in parts too.
  const part = await api("GET", "/admin/sandboxes?limit=1", admin);
  assert.equal(part.json.length, 1, part.text);
  assert.ok(part.headers.get("x-next-token"));
  await no(400, "limit must be between 1 and 100", "GET", "/v2/sandboxes?limit=0");
  await no(400, "limit must be between 1 and 100", "GET", "/v2/sandboxes?limit=101");
  await no(400, "limit must be between 1 and 1000", "GET", "/admin/sandboxes?limit=1001", admin);
  await no(400, "limit must be between 1 and 100", "GET", "/snapshots?limit=101");
  await no(400, "Invalid state: asleep", "GET", "/v2/sandboxes?state=running,asleep");
  await no(400, "Invalid order: up", "GET", "/v2/sandboxes?order=up");
  await no(400, "Invalid next token", "GET", "/v2/sandboxes?nextToken=nonsense");
  await no(400, "Invalid metadata filter", "GET", "/v2/sandboxes?metadata=kind");
  const gone = `Sandbox "nosuch" doesn't exist or you don't have access to it`;
  await no(404, gone, "GET", "/sandboxes/nosuch");
  await no(404, gone, "DELETE", "/sandboxes/nosuch");
  await no(400, "templateID is required", "POST", "/sandboxes", user, {});
  const soon = { templateID: "base", timeout: 0 };
  await no(400, "Timeout must be greater than 0", "POST", "/sandboxes", user, soon);
  const at = `/sandboxes/${one.sandboxId}`;
  await no(400, "timeout is required", "POST", `${at}/timeout`, user, {});
  // A key stands for one request.
  const once = { ...user, "Idempotency-Key": "once1" };
  const made = await api("POST", "/v2/sandboxes", once, { templateID: "base" });
  const again = await api("POST", "/v2/sandboxes", once, { templateID: "base" });
  assert.equal(again.json.sandboxID, made.json.sandboxID, again.text);
  const reused = "Idempotency-Key was already used with a different request";
  await no(409, reused, "POST", "/v2/sandboxes", once, { templateID: "base", timeout: 99 });
  const shape = "Idempotency-Key must match ^[a-z0-9]{1,255}$";
  const bad = { ...user, "Idempotency-Key": "No-such" };
  await no(400, shape, "POST", "/v2/sandboxes", bad, { templateID: "base" });
  await no(400, "start must be >= 0", "GET", `${at}/metrics?start=-1`);
  await no(400, "start must not be after end", "GET", `${at}/metrics?start=5&end=4`);
  // A long range gives one sample of each stretch of it, the latest.
  const history = `${process.env.MICROVM_HOME}/machines/${one.sandboxId}/metrics.jsonl`;
  const sample = (at) => JSON.stringify({ cpuCount: 1, timestampUnix: at });
  execSync(`sudo tee -a ${history} >/dev/null`, {
    input: [1000, 1001, 1031, 1059, 1061].map(sample).join("\n") + "\n",
  });
  const times = async (query) =>
    (await api("GET", `${at}/metrics?${query}`)).json.map((m) => m.timestampUnix);
  assert.deepEqual(await times("start=990&end=1070"), [1001, 1031, 1059, 1061]);
  assert.deepEqual(await times("start=990&end=8190"), [1001, 1031, 1061]);
  const many = Array.from({ length: 101 }, (_, i) => `a${i}`).join(",");
  await no(
    400,
    "at most 100 sandbox IDs are allowed",
    "GET",
    `/sandboxes/metrics?sandbox_ids=${many}`,
  );
  const logs = `/v2/sandboxes/${one.sandboxId}/logs`;
  await no(400, "limit must be between 0 and 1000", "GET", `${logs}?limit=1001`);
  await no(400, "cursor must be >= 0", "GET", `${logs}?cursor=-1`);
  await no(400, "Invalid direction: sideways", "GET", `${logs}?direction=sideways`);
  await no(400, "Invalid level: loud", "GET", `${logs}?level=loud`);
  await no(
    400,
    "search must be at most 256 characters",
    "GET",
    `${logs}?search=${"a".repeat(257)}`,
  );
  // An entry has its fields; a v1 line is those, the level and the message.
  const [entry] = (await api("GET", `${logs}?direction=forward`, user)).json.logs;
  assert.deepEqual(entry.fields, { logger: "microvm" });
  const [line] = (await api("GET", `/sandboxes/${one.sandboxId}/logs`, user)).json.logs;
  assert.deepEqual(JSON.parse(line.line), {
    level: entry.level,
    message: entry.message,
    logger: "microvm",
  });
  const hook = { name: "h", url: "https://example.com/h", events: ["sandbox.lifecycle.killed"] };
  const hooked = (change) => [user, { ...hook, signatureSecret: "s", ...change }];
  await no(
    400,
    "name must be 1-255 characters",
    "POST",
    "/events/webhooks",
    ...hooked({ name: " " }),
  );
  await no(400, "events must not be empty", "POST", "/events/webhooks", ...hooked({ events: [] }));
  const long = "s".repeat(513);
  await no(
    400,
    "signatureSecret must be 1-512 characters",
    "POST",
    "/events/webhooks",
    ...hooked({ signatureSecret: long }),
  );
  const odd = await api("POST", "/events/webhooks", ...hooked({ events: ["sandbox.born"] }));
  assert.match(odd.json.message, /^unknown event type 'sandbox.born', expected one of: /);
  await no(400, "limit must be between 1 and 100", "GET", "/events/sandboxes?limit=101");
  await no(400, "orderAsc must be a boolean", "GET", "/events/sandboxes?orderAsc=yes");
  assert.equal((await api("GET", "/events/sandboxes")).json.length, 10);
  const secret = (change) => [user, { name: "rules", value: "v", ...change }];
  await no(
    400,
    "Secret name may only contain letters, digits, '_' and '-'",
    "POST",
    "/secrets",
    ...secret({ name: "a.b" }),
  );
  await no(
    400,
    "Secret names must not start with 'sec_'",
    "POST",
    "/secrets",
    ...secret({ name: "SEC_x" }),
  );
  await no(
    400,
    "Secret value must be at most 65536 bytes",
    "POST",
    "/secrets",
    ...secret({ value: "v".repeat(65537) }),
  );
  const crowd = Object.fromEntries(Array.from({ length: 33 }, (_, i) => [`k${i}`, "v"]));
  await no(
    400,
    "Secret metadata may have at most 32 entries",
    "POST",
    "/secrets",
    ...secret({ metadata: crowd }),
  );
  assert.equal((await api("POST", "/secrets", ...secret({}))).status, 201);
  await no(409, "Secret with name 'rules' already exists", "POST", "/secrets", ...secret({}));
  // As vibemon shows one: nothing of the value, and no stand-in for it.
  const kept = (await api("GET", "/secrets/rules", user)).json;
  const fields = ["createdAt", "currentVersion", "metadata", "name", "secretID", "updatedAt"];
  assert.deepEqual(Object.keys(kept).sort(), fields);
  const unread = "Failed to deserialize the JSON body into the target type: missing field";
  await no(422, `${unread} \`value\``, "POST", "/secrets", user, { name: "other" });
  await no(422, `${unread} \`name\``, "POST", "/secrets", user, { value: "v" });
  await no(404, "Secret 'nosuch' not found", "GET", "/secrets/nosuch");
  await api("DELETE", "/secrets/rules");
  await no(400, "name must be 1-255 characters", "POST", "/api-keys", user, { name: "" });
  const longNamed = await api("POST", "/api-keys", user, { name: ` ${"n".repeat(200)} ` });
  assert.equal(longNamed.status, 201, longNamed.text);
  assert.deepEqual([longNamed.json.name, longNamed.json.lastUsed], ["n".repeat(200), null]);
  assert.equal((await api("DELETE", `/api-keys/${longNamed.json.id}`, user)).status, 204);
  // Who made it, and when it was last used.
  const used = (await api("POST", "/api-keys", user, { name: "used" })).json;
  assert.equal(used.createdBy, null);
  assert.equal((await api("GET", "/sandboxes", { "X-API-KEY": used.key })).status, 200);
  const listed = (await api("GET", "/api-keys", user)).json.find((k) => k.id === used.id);
  assert.match(listed.lastUsed, /^\d{4}-/);
  await api("DELETE", `/api-keys/${used.id}`, user);
  await no(404, "API key 'gone' not found", "DELETE", "/api-keys/gone", user);
  await no(404, "API key 'gone' not found", "PATCH", "/api-keys/gone", user, { name: "x" });
  // Backward unless said, and from the time that the cursor names.
  const back = (await api("GET", logs)).json.logs;
  const forth = (await api("GET", `${logs}?direction=forward`)).json.logs;
  assert.ok(forth.length > 0);
  assert.deepEqual(back, forth.toReversed());
  const later = Date.now() + 60_000;
  assert.deepEqual((await api("GET", `${logs}?direction=forward&cursor=${later}`)).json.logs, []);
  await api("DELETE", `/sandboxes/${made.json.sandboxID}`);
  await one.kill();
  await two.kill();
});

// Starts a build through the server of a recipe on the image that is there.
await step("an image from a registry is made ready before its steps", async () => {
  // As one that was pulled before, so that no registry is needed. Without a PATH
  // the script stops at its first program, and leaves this machine as it is.
  const dir = `${process.env.MICROVM_HOME}/images/pulled`;
  const about = { of: "pulled", key: "p", env: ["PATH=/nowhere"] };
  execSync(`sudo mkdir -p ${dir} && sudo cp ${process.env.MICROVM_HOME}/images/base/disk ${dir}/`);
  execSync(`sudo tee ${dir}/about.json >/dev/null`, { input: JSON.stringify(about) });
  const at = await build("ready-made", [], { fromImage: "pulled" });
  const end = await ends(at);
  assert.equal(end.status, "error");
  // Said plainly, and not with the whole script that failed.
  assert.match(end.reason.message, /^the base image could not be made ready \(exit code 127\)/);
  assert.ok(end.reason.message.length < 200, end.reason.message);
});

await step("build steps through the API run as vibemon runs them", async () => {
  const run = (command, as = "") => ({ type: "RUN", args: as ? [command, as] : [command] });
  const hash = "cd".repeat(32);
  const steps = [
    { type: "ENV", args: ["A", "x"] },
    // A value is filled in from what was set before its step, not beside it.
    { type: "ENV", args: ["B", "$A-y", "D", "<$B>"] },
    { type: "ARG", args: ["C", ""] },
    // As the user `user`, whom every build has, as vibemon's.
    run('test "$B" = x-y && test "$D" = "<>" && test -z "$C" && test "$(id -un)" = user'),
    run('test "$(id -un)" = nobody', "nobody"),
    // The user of one step does not stay for the next.
    run('test "$(id -un)" = user'),
    { type: "USER", args: ["stepper", "true"] },
    run('test "$(id -un)" = stepper && sudo -n true'),
    // Without a WORKDIR, a command and a file are in the home of the user.
    run('test "$PWD" = /home/stepper'),
    { type: "COPY", args: ["sub/*.sh", "bin/", "", "0750"], filesHash: hash },
    run('test "$(stat -c %U:%a bin/go.sh)" = stepper:750'),
  ];
  execSync("mkdir -p /tmp/copied/sub && echo true >/tmp/copied/sub/go.sh");
  const tar = execSync("tar -czf - -C /tmp/copied sub");
  await api("POST", "/v3/templates", user, { name: "stepped" });
  const upload = await api("GET", `/templates/stepped/files/${hash}`, user);
  await fetch(upload.json.url, { method: "PUT", body: tar });
  const built = await build("stepped", steps);
  const done = await ends(built);
  assert.equal(done.status, "ready", JSON.stringify(done));
  // Each line has its own time, and the step that it came from.
  const lines = (await api("GET", `${built}/logs`)).json.logs;
  assert.match(lines[0].message, /^Building template [a-z0-9-]+\/[0-9a-f-]{36}$/);
  assert.ok(!("step" in lines[0]));
  assert.match(lines.at(-1).message, /^Build finished, took \d+s$/);
  const at = (word) => lines.find((l) => l.message.includes(word));
  assert.equal(at("FROM") ? at("FROM").step : "base", "base");
  assert.equal(at("sudo -n true").step, "8");
  assert.equal(at("COPY").step, "10");
  const times = lines.map((l) => Date.parse(l.timestamp));
  assert.deepEqual(
    times,
    times.toSorted((a, b) => a - b),
  );
  assert.match(lines[0].timestamp, /\.\d{3}Z$/);
  // A line of a log of before has no time of its own, and is still read.
  execSync(
    `echo 'a line of before' | sudo tee -a ${process.env.MICROVM_HOME}/builds/${built.split("/").at(-1)}/log`,
  );
  const old = (await api("GET", `${built}/logs`)).json.logs.at(-1);
  assert.deepEqual([old.message, old.level], ["a line of before", "info"]);
  await api("DELETE", "/templates/stepped");
  for (const [step, message] of [
    [{ type: "FETCH", args: ["x"] }, /command type FETCH is not implemented/],
    [{ type: "ENV", args: ["A"] }, /invalid step 1 \(ENV\): expected key\/value pairs/],
  ]) {
    const { json } = await api("POST", "/v3/templates", user, { name: "stepped" });
    const at = `/v2/templates/stepped/builds/${json.buildID}`;
    const r = await api("POST", at, user, { fromImage: "base", steps: [step] });
    assert.equal(r.status, 400, r.text);
    assert.match(r.json.message, message);
    await api("DELETE", "/templates/stepped");
  }
});
await step("a service is waited for as vibemon waits for it", async () => {
  const served = async (name, startCmd, readyCmd) =>
    ends(await build(name, [], { startCmd, readyCmd }));
  // A start command that ends well, as one that leaves a daemon does, is no failure.
  const daemon = await served(
    "daemon",
    "true",
    "test -e /tmp/later || { touch /tmp/later; false; }",
  );
  assert.equal(daemon.status, "ready", JSON.stringify(daemon));
  const broken = await served("broken", "exit 3", "false");
  assert.equal(broken.status, "error");
  assert.match(broken.reason.message, /exit 3 ended with 3 before it was ready/);
  // Nothing says when it is ready: it is given 20 seconds.
  const before = Date.now();
  const unasked = await served("unasked", "sleep 100", "");
  assert.equal(unasked.status, "ready", JSON.stringify(unasked));
  assert.ok(Date.now() - before >= 20_000);
  // Without the memory in which it was going, the service is started again.
  const kept = await served("kept", "echo up >>/tmp/started", "test -e /tmp/started");
  assert.equal(kept.status, "ready", JSON.stringify(kept));
  const marks = () => Number(execSync("sudo sh -c 'wc -l </tmp/started'", { encoding: "utf8" }));
  cli("forget", "kept");
  execSync("sudo rm -f /tmp/started");
  const cold = await Sandbox.create("kept", { timeoutMs: 60_000 });
  assert.equal(marks(), 1);
  const at = `/sandboxes/${cold.sandboxId}`;
  assert.equal((await api("POST", `${at}/pause`, user, { memory: false })).status, 204);
  await api("POST", `${at}/resume`, user, { timeout: 60 });
  assert.equal(marks(), 2);
  await cold.kill();
  for (const name of ["daemon", "broken", "unasked", "kept"]) {
    await api("DELETE", `/templates/${name}`);
  }
});

await step("each try at a webhook is a delivery, listed and counted as vibemon does", async () => {
  // Fails the first time it is told of anything, and takes it after that.
  let told = 0;
  const receiver = createServer((q, a) => {
    q.resume();
    q.on("end", () => {
      a.statusCode = told++ ? 200 : 500;
      a.setHeader("Set-Cookie", "kept=back");
      a.end("noted");
    });
  });
  await new Promise((done) => receiver.listen(0, "127.0.0.1", done));
  const hook = await api("POST", "/events/webhooks", user, {
    name: "counted",
    url: `http://127.0.0.1:${receiver.address().port}/hook`,
    signatureSecret: "made-up-for-this-test",
    events: ["sandbox.lifecycle.killed"],
  });
  assert.equal(hook.status, 201, hook.text);
  const at = `/events/webhooks/${hook.json.id}`;
  await (await Sandbox.create("base", { timeoutMs: 60_000 })).kill();
  let page;
  for (let i = 0; i < 100; i++) {
    page = (await api("GET", `${at}/deliveries`, user)).json;
    if (page.data[0]?.attempts.length === 2) break;
    await pause(100);
  }
  const [event] = page.data;
  assert.equal(event.eventType, "sandbox.lifecycle.killed");
  const [first, second] = event.attempts;
  assert.deepEqual(
    [first.status, first.errorClass, first.responseHttpStatusCode, first.responseBody],
    ["failed", "http_error", 500, "noted"],
  );
  assert.deepEqual([second.status, second.errorClass], ["success", null]);
  assert.notEqual(first.id, second.id);
  assert.match(first.requestHeaders, /"e2b-signature":"\[REDACTED\]"/);
  assert.match(first.responseHeaders, /"set-cookie":"\[REDACTED\]"/);
  assert.equal(JSON.parse(first.requestBody).sandboxId, event.sandboxId);
  assert.equal(page.nextCursor, null);
  const failed = (await api("GET", `${at}/deliveries?deliveryStatus=failed`, user)).json.data;
  assert.equal(failed[0].attempts.length, 1);
  const stats = (await api("GET", `${at}/stats`, user)).json;
  assert.deepEqual([stats.total, stats.failed, stats.buckets[0].total >= 1], [2, 1, true]);
  assert.ok(stats.durationMs.maximum >= stats.durationMs.minimum);
  // Both ends of a span of time hold.
  const span = async (query) => {
    const listed = (await api("GET", `${at}/deliveries?${query}`, user)).json.data;
    const counted = (await api("GET", `${at}/stats?${query}`, user)).json.total;
    return [listed.length, counted];
  };
  const around = (ms) => new Date(Date.parse(first.timestamp) + ms).toISOString();
  assert.deepEqual(await span(`start=${around(-60_000)}&end=${around(60_000)}`), [1, 2]);
  assert.deepEqual(await span(`start=${around(60_000)}`), [0, 0]);
  assert.deepEqual(await span(`end=${around(-60_000)}`), [0, 0]);
  for (const [query, message] of [
    ["limit=0", "limit must be between 1 and 100"],
    ["cursor=nowhere", "Invalid cursor"],
    ["start=yesterday", "start must be an RFC 3339 timestamp"],
    ["deliveryStatus=odd", "deliveryStatus must be 'success' or 'failed'"],
  ]) {
    const got = await api("GET", `${at}/deliveries?${query}`, user);
    assert.deepEqual([got.status, got.json.message], [400, message]);
  }
  await api("DELETE", at, user);
  receiver.close();
});

await step("two builds at once, their log, and cancelling", async () => {
  // Both stand-ins see the same account database. Exercise concurrent setup
  // of the same new account, including its group and sudoers entry.
  const setup = { type: "USER", args: ["builderpair", "true"] };
  const check = { type: "RUN", args: ['test "$(id -un)" = builderpair && sudo -n true'] };
  const [a, b] = await Promise.all([
    build("one", [setup, check, { type: "RUN", args: ["echo made-here"] }]),
    build("two", [{ type: "ENV", args: ["B", "2"] }, setup, check]),
  ]);
  for (const at of [a, b]) {
    const end = await ends(at);
    assert.equal(
      end.status,
      "ready",
      JSON.stringify({ reason: end.reason?.message, tail: end.logEntries.slice(-2) }),
    );
  }
  const log = await api("GET", `${a}/logs`);
  assert.match(JSON.stringify(log.json.logs), /RUN .*echo made-here/);
  const slow = await build("slow", [{ type: "RUN", args: ["sleep 30"] }]);
  await waitForSleep(slow, user);
  const cancelled = await api("POST", "/admin/teams/local/builds/cancel", admin);
  assert.equal(cancelled.json.cancelledCount, 1, cancelled.text);
  const ended = await ends(slow);
  assert.deepEqual(
    [ended.status, ended.reason.message],
    ["error", "The build was cancelled by an administrator."],
  );
});
await step("a message of a build's log is cut at 16 KiB, between characters", async () => {
  // Three bytes each: 16 KiB ends in the middle of one.
  const at = await build("long-winded", [
    { type: "RUN", args: ["printf '%.0s\u20ac' $(seq 9000); echo"] },
  ]);
  assert.equal((await ends(at)).status, "ready");
  const { json } = await api("GET", `${at}/logs`);
  const long = json.logs.map((l) => l.message).find((m) => m.startsWith("\u20ac"));
  assert.equal(Buffer.byteLength(long), 16_383);
  assert.doesNotMatch(long, /\ufffd/);
  await api("DELETE", "/templates/long-winded");
});
await step(
  "a build goes on with its parent's commands, and an old SDK builds as root",
  async () => {
    const parent = await build("served", [], {
      startCmd: "touch /var/tmp/served",
      readyCmd: "test -e /var/tmp/served",
    });
    assert.equal((await ends(parent)).status, "ready");
    const whoami = [{ type: "RUN", args: ["id -un >/var/tmp/who"] }];
    for (const [name, agent, from, who] of [
      ["child", "e2b-js-sdk/2.4.0", { fromTemplate: "served" }, "user"],
      ["older", "e2b-python-sdk/2.2.9", { fromImage: "base" }, "root"],
    ]) {
      execSync("sudo rm -f /var/tmp/served /var/tmp/who");
      const { json } = await api("POST", "/v3/templates", user, { name });
      const at = `/templates/${name}/builds/${json.buildID}`;
      const headers = { ...user, "user-agent": agent };
      const body = { ...from, steps: whoami, force: true };
      const started = await api("POST", `/v2${at}`, headers, body);
      assert.equal(started.status, 202, started.text);
      const end = await ends(at);
      assert.equal(end.status, "ready", JSON.stringify(end));
      assert.equal(execSync("cat /var/tmp/who").toString().trim(), who);
      // Neither command was set, so the parent's ran again.
      if (from.fromTemplate) execSync("test -e /var/tmp/served");
    }
  },
  60_000,
);

await step(
  "a build that runs too long is ended",
  async () => {
    const at = await build("endless", [{ type: "RUN", args: ["sleep 300"] }]);
    const end = await ends(at, user, 90_000);
    assert.deepEqual(
      [end.status, end.reason.message],
      ["error", "build status polling timed out. Maximum build time is 1h0m0s."],
    );
  },
  100_000,
);

await step("a step that skips the cache is done again, and those after it", async () => {
  const kept = async (force) => {
    const steps = ["echo one", "echo two", "echo three"].map((c, i) => ({
      type: "RUN",
      args: [c],
      force: i === force,
    }));
    const at = await build("forced", steps);
    assert.equal((await ends(at)).status, "ready");
    const lines = (await api("GET", `${at}/logs`)).json.logs.map((l) => l.message);
    return ["one", "two", "three"].map((w) =>
      lines.some((l) => l.includes(`echo ${w}`) && l.endsWith("(kept)")),
    );
  };
  await kept();
  assert.deepEqual(await kept(), [true, true, true]);
  assert.deepEqual(await kept(1), [true, false, false]);
});

await step("an archive unpacks with its attributes, times and hidden files", async () => {
  // Made with GNU tar, as layers are: an attribute in a pax header, a folder
  // older than what is in it, and a file that hides what was in a folder.
  const work = "/var/tmp/unpack";
  execSync(
    `sudo rm -rf ${work} && mkdir -p ${work}/context ${work}/tree/kept ${work}/tree/emptied ${work}/to/emptied/old ${work}/to/kept &&
     cd ${work}/tree && echo new >kept/new && echo new >emptied/new && : >emptied/.wh..wh..opq && : >kept/.wh.gone &&
     echo old >${work}/to/emptied/old/file && echo old >${work}/to/kept/gone && echo old >${work}/to/kept/stays &&
     setfattr -n user.made -v here kept/new && touch -d @1000000000 kept emptied &&
     tar --xattrs --format=posix --sort=name --pax-option=SCHILY.xattr.com.apple.provenance:=mac \
       -cf ${work}/context/layer.tar kept emptied &&
     truncate -s 8M holes && for at in 0 1 2 3 4 5 6; do printf part$at | dd of=holes bs=1M seek=$at conv=notrunc status=none; done &&
     tar --format=gnu --sparse -cf ${work}/context/holes.tar holes &&
     echo squeezed >squeezed && tar -cf - squeezed holes | zstd -q -19 >${work}/context/more.tar.zst`,
  );
  writeFileSync(
    `/tmp/sdk/Recipe`,
    `FROM base\nADD layer.tar ${work}/to/\nADD holes.tar ${work}/to/\nADD more.tar.zst ${work}/to/zstd/\n`,
  );
  execSync(`sudo cp /tmp/sdk/Recipe ${work}/context/Dockerfile`);
  execSync(
    `sudo env MICROVM_HOME=${process.env.MICROVM_HOME} MV_GUEST=${process.env.MV_GUEST} MICROVM_KERNEL=/bin/true ${process.env.MICROVM_BIN} build ${work}/context --as unpacked`,
  );
  const said = (command) => execSync(`sudo ${command}`).toString().trim();
  assert.equal(
    said(`find ${work}/to -type f | sort`),
    ["emptied/new", "holes", "kept/new", "kept/stays", "zstd/holes", "zstd/squeezed"]
      .map((f) => `${work}/to/${f}`)
      .join("\n"),
  );
  // Seven parts of a sparse file, more than its header holds.
  said(`cmp ${work}/tree/holes ${work}/to/holes`);
  // One packed with zstd, which the machine itself unpacks.
  said(`cmp ${work}/tree/holes ${work}/to/zstd/holes`);
  assert.equal(said(`cat ${work}/to/zstd/squeezed`), "squeezed");
  assert.equal(said(`getfattr --only-values -n user.made ${work}/to/kept/new`), "here");
  assert.equal(said(`stat -c %Y ${work}/to/kept ${work}/to/emptied`), "1000000000\n1000000000");
  cli("images", "--remove", "unpacked");
});

await step("a deleted template leaves nothing, and old steps go", async () => {
  const left = (what) =>
    execSync(`sudo sh -c 'ls ${process.env.MICROVM_HOME}/${what} 2>/dev/null | wc -l'`, {
      encoding: "utf8",
    }).trim();
  const build_ = async () => {
    const at = await build("swept", [{ type: "RUN", args: ["echo swept"] }]);
    assert.equal((await ends(at)).status, "ready");
  };
  const before = Number(left("builds"));
  await build_();
  assert.equal(Number(left("builds")), before + 1);
  assert.ok(Number(left("steps")) > 0);
  assert.equal((await api("DELETE", "/templates/swept")).status, 204);
  assert.equal(Number(left("builds")), before);
  const hash = "ab".repeat(32);
  const file = () => api("GET", `/templates/base/files/${hash}`);
  const sent = await file();
  assert.equal(sent.json.present, false);
  const put = (url, body) => fetch(url, { method: "PUT", body });
  const plain = await put(sent.json.url, "a file for a build");
  assert.equal((await plain.json()).message, "upload must be a tar or gzip-compressed tar archive");
  const forged = await put(sent.json.url.replace(/expires=\d+/, "expires=1"), "x");
  assert.equal(forged.status, 403);
  assert.equal((await forged.json()).message, "invalid or expired upload signature");
  // An empty tar is one.
  assert.equal((await put(sent.json.url, new Uint8Array(1024))).status, 200);
  assert.equal((await file()).json.present, true);
  // No more than 48 steps are kept: those used last.
  const steps = `${process.env.MICROVM_HOME}/steps`;
  execSync(
    `sudo sh -c 'for i in $(seq 1 60); do mkdir -p ${steps}/old-$i && touch -d "@$(($(date +%s) - 7200 + i))" ${steps}/old-$i; done'`,
  );
  const stale = () =>
    execSync(`sudo sh -c 'find ${steps} -mindepth 1 -maxdepth 1 -mmin +30 | wc -l'`, {
      encoding: "utf8",
    }).trim();
  execSync(`sudo sh -c 'touch -d "1 hour ago" ${steps}/*'`);
  const all = Number(left("steps"));
  await build_();
  assert.equal(left("steps"), "48");
  // The step that was done before and used again is no longer stale.
  assert.ok(Number(stale()) < 48, `${stale()} of ${all} are stale`);
  // And no more of the disk than allowed: the one that alone takes more goes first.
  execSync(`sudo sh -c 'mkdir ${steps}/big && head -c 3000000 /dev/urandom >${steps}/big/disk'`);
  execSync(`sudo touch -d "1 day ago" ${steps}/big`);
  await restart("MICROVM_STEP_CACHE_MB=2");
  await build_();
  assert.equal(execSync(`sudo ls ${steps} | grep -c '^big$' || true`, { encoding: "utf8" }), "0\n");
  await restart("MICROVM_STEP_DAYS=0");
  assert.equal((await file()).json.present, false);
  await build_();
  assert.equal(left("steps"), "0");
  assert.equal(left("uploads"), "0");
  await restart("");
});
await step("private registries: a password, Amazon, Google, and a mirror", async () => {
  const seen = [];
  const sha = (b) => "sha256:" + createHash("sha256").update(b).digest("hex");
  const config = Buffer.from("{}");
  const plain = Buffer.from(
    JSON.stringify({ config: { digest: sha(config), size: config.length }, layers: [] }),
  );
  let manifest = plain;
  let full = false;
  const { publicKey, privateKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
  let login = "";
  const layers = [1, 2, 3, 4].map((n) => Buffer.alloc(300_000 + n, `layer ${n}`));
  const blobs = new Map(layers.map((b) => [`/v2/team/tool/blobs/${sha(b)}`, b]));
  let held = 0;
  let most = 0;
  const cut = new Set();
  const registry = createServer((q, a) => {
    let body = "";
    q.on("data", (d) => (body += d));
    q.on("end", () => {
      seen.push({ url: q.url, headers: q.headers, body });
      if (full) return a.writeHead(429, { "Retry-After": "3600" }).end("too many");
      if (q.url === "/ecr") {
        const token = Buffer.from("AWS:from-ecr").toString("base64");
        return a.end(JSON.stringify({ authorizationData: [{ authorizationToken: token }] }));
      }
      if (q.url === "/google") return a.end(JSON.stringify({ access_token: "from-google" }));
      if (login && q.headers.authorization !== "Basic " + Buffer.from(login).toString("base64")) {
        return a.writeHead(401, { "WWW-Authenticate": 'Basic realm="r"' }).end();
      }
      if (q.url.endsWith("/manifests/1")) return a.end(manifest);
      if (q.url.endsWith(sha(config))) return a.end(config);
      const blob = blobs.get(q.url);
      if (!blob) return a.writeHead(404).end();
      // The second layer goes through another address.
      if (blob === layers[1])
        return a.writeHead(307, { Location: `/moved${q.url}` }).end("see there");
      return give(q, a, blob);
    });
  });
  // Slow enough to be seen side by side; each breaks off once, in the middle.
  function give(q, a, blob) {
    const from = Number(/bytes=(\d+)-/.exec(q.headers.range ?? "")?.[1] ?? 0);
    most = Math.max(most, ++held);
    a.on("close", () => held--);
    a.writeHead(from ? 206 : 200, {
      "Content-Length": blob.length - from,
      ...(from && { "Content-Range": `bytes ${from}-${blob.length - 1}/${blob.length}` }),
    });
    setTimeout(() => {
      if (cut.has(blob)) return a.end(blob.subarray(from));
      cut.add(blob);
      a.write(blob.subarray(from, from + 100_000), () => setTimeout(() => a.destroy(), 100));
    }, 300);
  }
  const moved = registry.listeners("request")[0];
  registry.removeAllListeners("request");
  registry.on("request", (q, a) => {
    if (!q.url.startsWith("/moved")) return moved(q, a);
    seen.push({ url: q.url, headers: q.headers });
    give(q, a, blobs.get(q.url.slice("/moved".length)));
  });
  await new Promise((done_) => registry.listen(0, "127.0.0.1", done_));
  const at = `127.0.0.1:${registry.address().port}`;
  await restart(`MICROVM_ECR_URL=http://${at}/ecr MICROVM_MIRROR=${at}`);
  // The box has no tool to make disks, so a build ends there, after the registry
  // has let it read.
  const pulls = async (fromImage, fromImageRegistry) => {
    seen.length = 0;
    const made = await api("POST", "/v3/templates", user, { name: "private" });
    const path = `/templates/private/builds/${made.json.buildID}`;
    const begun = await api("POST", `/v2${path}`, user, {
      fromImage,
      fromImageRegistry,
      steps: [],
    });
    assert.equal(begun.status, 202);
    for (const page of [`${path}/logs?limit=101`, `${path}/status?limit=101`]) {
      const r = await api("GET", page, user);
      assert.deepEqual([r.status, r.json.message], [400, "limit must be between 0 and 100"], page);
    }
    return (await ends(path)).reason.message;
  };
  login = "me:secret";
  const image = `${at}/team/tool:1`;
  assert.match(await pulls(image), /no team\/tool/);
  const basic = { type: "registry", username: "me", password: "secret" };
  assert.match(await pulls(image, basic), /mke2fs/);
  assert.match(await pulls(image, { ...basic, password: "wrong" }), /no team\/tool/);
  const left = execSync(
    `sudo sh -c 'find ${process.env.MICROVM_HOME} -name registry.json | wc -l'`,
    { encoding: "utf8" },
  );
  assert.equal(left.trim(), "0");

  login = "AWS:from-ecr";
  const keys = {
    type: "aws",
    awsAccessKeyId: "AKID",
    awsSecretAccessKey: "not-a-real-key",
    awsRegion: "eu-west-1",
  };
  assert.match(await pulls(image, keys), /mke2fs/);
  const ecr = seen.find((r) => r.url === "/ecr");
  const date = ecr.headers["x-amz-date"];
  const hmac = (key, text) => createHmac("sha256", key).update(text).digest();
  const hex = (text) => createHash("sha256").update(text).digest("hex");
  const scope = `${date.slice(0, 8)}/eu-west-1/ecr/aws4_request`;
  const signed = "content-type;host;x-amz-date;x-amz-target";
  const request = `POST\n/ecr\n\ncontent-type:${ecr.headers["content-type"]}\nhost:${at}\nx-amz-date:${date}\nx-amz-target:${ecr.headers["x-amz-target"]}\n\n${signed}\n${hex(ecr.body)}`;
  let key = "AWS4not-a-real-key";
  for (const part of scope.split("/")) key = hmac(key, part);
  const sum = hmac(key, `AWS4-HMAC-SHA256\n${date}\n${scope}\n${hex(request)}`).toString("hex");
  assert.equal(
    ecr.headers.authorization,
    `AWS4-HMAC-SHA256 Credential=AKID/${scope}, SignedHeaders=${signed}, Signature=${sum}`,
  );

  login = "oauth2accesstoken:from-google";
  const account = {
    client_email: "builder@project.test",
    private_key: privateKey.export({ type: "pkcs8", format: "pem" }),
    token_uri: `http://${at}/google`,
  };
  const google = { type: "gcp", serviceAccountJson: JSON.stringify(account) };
  assert.match(await pulls(image, google), /mke2fs/);
  const asked = seen.find((r) => r.url === "/google");
  const jwt = new URLSearchParams(asked.body).get("assertion").split(".");
  assert.ok(
    verify(
      "sha256",
      Buffer.from(`${jwt[0]}.${jwt[1]}`),
      publicKey,
      Buffer.from(jwt[2], "base64url"),
    ),
  );
  assert.equal(JSON.parse(Buffer.from(jwt[1], "base64url")).iss, "builder@project.test");

  // A layer of a kind that cannot be unpacked, and a registry that is full.
  login = "";
  manifest = Buffer.from(
    JSON.stringify({
      config: { digest: sha(config), size: config.length },
      layers: [{ mediaType: "application/x-nonsense", digest: sha(config), size: 2 }],
    }),
  );
  assert.match(await pulls(image), /unsupported layer media type application\/x-nonsense/);
  full = true;
  assert.match(await pulls(image), /registry rate limit exceeded \(HTTP 429\).*too many/);
  full = false;
  manifest = Buffer.concat([plain, Buffer.alloc(5 * 1024 * 1024, " ")]);
  assert.match(await pulls(image), /manifest larger than 4 MiB/);
  manifest = plain;

  // Layers come three at once, and one that broke off goes on where it stopped.
  const tar = "application/vnd.oci.image.layer.v1.tar";
  manifest = Buffer.from(
    JSON.stringify({
      config: { digest: sha(config), size: config.length },
      layers: layers.map((b) => ({ mediaType: tar, digest: sha(b), size: b.length })),
    }),
  );
  seen.length = 0;
  assert.match(await pulls(image), /mke2fs/);
  assert.equal(most, 3);
  for (const b of layers) {
    const asked = seen.filter((r) => r.url.endsWith(sha(b))).map((r) => r.headers.range ?? "");
    assert.ok(asked.includes("bytes=100000-"), `${asked}`);
  }
  manifest = plain;

  // Docker Hub's images are asked of the mirror first.
  login = "";
  assert.match(await pulls("team/tool:1"), /mke2fs/);
  assert.equal(seen[0].url, "/v2/team/tool/manifests/1");
  registry.close();
  registry.closeAllConnections();
  await restart("");
});
await step(
  "a team may not send the server to the Mac or its network",
  async () => {
    // Stands for a service on the Mac, which nobody outside may reach.
    const touched = [];
    const inside = createServer((q, a) => {
      touched.push(q.url);
      a.writeHead(200).end("{}");
    });
    await new Promise((done_) => inside.listen(0, "127.0.0.1", done_));
    const hidden = `127.0.0.1:${inside.address().port}`;
    // A registry that the operator names, which tries to send the server on.
    const config = Buffer.from("{}");
    const sha = "sha256:" + createHash("sha256").update(config).digest("hex");
    let then = "";
    const registry = createServer((q, a) => {
      if (then === "redirect") {
        return a.writeHead(307, { Location: `http://${hidden}${q.url}` }).end();
      }
      if (then === "realm" || then === "token") {
        if (q.url.startsWith("/token")) {
          return a.end(JSON.stringify({ token: 'x"\nurl = "http://' + hidden + "/injected" }));
        }
        if (!q.headers.authorization) {
          const realm = then === "realm" ? `http://${hidden}/realm` : `http://${at}/token`;
          return a.writeHead(401, { "WWW-Authenticate": `Bearer realm="${realm}"` }).end();
        }
      }
      if (q.url.endsWith("/manifests/1")) {
        return a.end(JSON.stringify({ config: { digest: sha, size: 2 }, layers: [] }));
      }
      a.end(config);
    });
    await new Promise((done_) => registry.listen(0, "127.0.0.1", done_));
    const at = `127.0.0.1:${registry.address().port}`;
    const key = cli("team", "key", cli("team", "create", "reachers"), "ci");
    const team = { "X-API-KEY": key };
    let n = 0;
    const pulls = async (fromImage, fromImageRegistry) => {
      const name = `reach-${n++}`;
      const made = await api("POST", "/v3/templates", team, { name });
      const path = `/templates/${name}/builds/${made.json.buildID}`;
      const body = { fromImage, fromImageRegistry, steps: [] };
      assert.equal((await api("POST", `/v2${path}`, team, body)).status, 202);
      return (await ends(path, team)).reason?.message ?? "";
    };
    const shut = /not on the internet/;
    const port = inside.address().port;
    for (const host of [
      hidden,
      `localhost:${port}`,
      `0x7f.1:${port}`,
      "169.254.169.254",
      "10.0.0.1",
    ]) {
      assert.match(await pulls(`${host}/team/tool:1`), shut, host);
    }
    const { privateKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
    const account = {
      client_email: "builder@project.test",
      private_key: privateKey.export({ type: "pkcs8", format: "pem" }),
      token_uri: `http://${hidden}/google`,
    };
    const google = { type: "gcp", serviceAccountJson: JSON.stringify(account) };
    assert.match(await pulls("team/tool:1", google), shut);

    await restart(`MICROVM_TEAM_REACH=${at}`);
    const image = `${at}/team/tool:1`;
    // The named registry is read, up to the disk that the box cannot make.
    assert.match(await pulls(image), /mke2fs/);
    then = "redirect";
    assert.match(await pulls(image), shut);
    then = "realm";
    assert.match(await pulls(image), shut);
    then = "token";
    assert.match(await pulls(image), /token is not one/);

    // Webhooks and egress proxies are held the same way.
    const hook = await api("POST", "/events/webhooks", team, {
      name: "in",
      url: `http://${hidden}/hook`,
      signatureSecret: "made-up-for-this-test",
      events: ["sandbox.lifecycle.killed"],
    });
    assert.equal(hook.status, 201, hook.text);
    const theirs = { apiKey: key, timeoutMs: 60_000 };
    const proxied = await Sandbox.create("base", {
      ...theirs,
      network: { egressProxy: { address: hidden } },
    });
    const said = await proxied.commands.run(
      "curl -s -m 10 --noproxy '' http://93.184.216.34/ || true",
    );
    assert.match(said.stdout, /egress proxy is on the internet/);
    await proxied.kill();
    const delivered = () => api("GET", `/events/webhooks/${hook.json.id}/deliveries`, team);
    let sent = [];
    for (let i = 0; i < 50 && !sent.length; i++) {
      await pause(200);
      sent = (await delivered()).json.data;
    }
    assert.equal(sent[0]?.attempts[0].status, "failed", JSON.stringify(sent));
    assert.deepEqual(touched, []);
    await api("DELETE", `/events/webhooks/${hook.json.id}`, team);
    for (const s_ of [inside, registry]) {
      s_.close();
      s_.closeAllConnections();
    }
    await restart("");
  },
  90_000,
);
// An S3 that checks each request's signature, and a machine's metadata service.
const objectStore = async ({ denyPaused = false } = {}) => {
  const held = new Map();
  const seen = [];
  const hmac = (key, text) => createHmac("sha256", key).update(text).digest();
  const keys = {
    AccessKeyId: "ASIAFAKE",
    SecretAccessKey: "made-up-secret",
    Token: "made-up-session",
  };
  const signed = (q) => {
    const auth = q.headers.authorization ?? "";
    const [, names, sum] = auth.match(/SignedHeaders=([^,]+), Signature=(\w+)/) ?? [];
    if (!names) return false;
    const [path, query = ""] = q.url.split("?");
    const lines = names.split(";").map((n) => `${n}:${q.headers[n]}\n`);
    const request = [q.method, path, query, lines.join(""), names, "UNSIGNED-PAYLOAD"].join("\n");
    const date = q.headers["x-amz-date"];
    const scope = `${date.slice(0, 8)}/eu-west-3/s3/aws4_request`;
    let key = "AWS4" + keys.SecretAccessKey;
    for (const part of scope.split("/")) key = hmac(key, part);
    const hash = createHash("sha256").update(request).digest("hex");
    return hmac(key, `AWS4-HMAC-SHA256\n${date}\n${scope}\n${hash}`).toString("hex") === sum;
  };
  // Uploads in parts that are not done yet.
  const uploads = new Map();
  // The requests that are answered as if the keys had just run out.
  const late = { left: 0 };
  const server = createServer((q, a) => {
    const body = [];
    q.on("data", (d) => body.push(d));
    q.on("end", () => {
      seen.push(`${q.method} ${q.url}`);
      if (q.url === "/latest/api/token") return a.end("imds-session");
      if (q.url === "/container-keys") {
        if (q.headers.authorization !== "pod-token") return a.writeHead(401).end();
        return a.end(JSON.stringify(keys));
      }
      // STS: keys for a role, against the token of a pod's account.
      if (q.method === "POST" && q.url === "/") {
        const form = new URLSearchParams(Buffer.concat(body).toString());
        const right =
          form.get("Action") === "AssumeRoleWithWebIdentity" &&
          form.get("RoleArn") === "arn:aws:iam::1:role/fleet" &&
          form.get("WebIdentityToken") === "account.token+1";
        if (!right) return a.writeHead(403).end();
        return a.end(
          `<Credentials><AccessKeyId>${keys.AccessKeyId}</AccessKeyId><SecretAccessKey>${keys.SecretAccessKey}</SecretAccessKey><SessionToken>${keys.Token}</SessionToken></Credentials>`,
        );
      }
      if (q.url.startsWith("/latest/meta-data/")) {
        if (q.headers["x-aws-ec2-metadata-token"] !== "imds-session") return a.writeHead(401).end();
        return a.end(q.url.endsWith("/") ? "the-role" : JSON.stringify(keys));
      }
      if (q.url.startsWith("/computeMetadata/")) {
        assert.equal(q.headers["metadata-flavor"], "Google");
        return a.end(JSON.stringify({ access_token: "gcp-token" }));
      }
      const google = q.headers.authorization === "Bearer gcp-token";
      if (!google && (!signed(q) || q.headers["x-amz-security-token"] !== keys.Token)) {
        return a.writeHead(403).end();
      }
      if (late.left > 0) {
        late.left--;
        return a.writeHead(400).end("<Error><Code>ExpiredToken</Code></Error>");
      }
      const url = new URL(q.url, "http://s3");
      const name = decodeURIComponent(q.url.split("?")[0].slice("/bucket/".length));
      if (denyPaused && name.startsWith("fleet/paused/")) return a.writeHead(403).end();
      if (url.searchParams.get("list-type")) {
        const prefix = url.searchParams.get("prefix");
        let all = [...held].filter(([k]) => k.startsWith(prefix)).sort();
        // With a delimiter, what is further down is named by its folder alone.
        const folders = new Set();
        if (url.searchParams.get("delimiter") === "/") {
          all = all.filter(([k]) => {
            const slash = k.indexOf("/", prefix.length);
            if (slash >= 0) folders.add(k.slice(0, slash + 1));
            return slash < 0;
          });
        }
        const one = ([k, v]) =>
          `<Contents><Key>${k.replaceAll("&", "&amp;")}</Key><LastModified>2026-01-02T03:04:05.000Z</LastModified><ETag>&quot;${createHash("md5").update(v).digest("hex")}&quot;</ETag><Size>${v.length}</Size></Contents>`;
        const under = (k) => `<CommonPrefixes><Prefix>${k}</Prefix></CommonPrefixes>`;
        return a.end(
          `<ListBucketResult>${all.map(one).join("")}${[...folders].map(under).join("")}</ListBucketResult>`,
        );
      }
      const upload = url.searchParams.get("uploadId");
      if (q.method === "POST" && url.searchParams.has("uploads")) {
        uploads.set(`u${uploads.size}`, []);
        return a.end(`<Result><UploadId>u${uploads.size - 1}</UploadId></Result>`);
      }
      if (q.method === "PUT" && upload) {
        const part = Buffer.concat(body);
        uploads.get(upload)[url.searchParams.get("partNumber") - 1] = part;
        a.setHeader("ETag", `"${createHash("md5").update(part).digest("hex")}"`);
        return a.end();
      }
      if (q.method === "POST" && upload) {
        const parts = uploads.get(upload);
        const named = [
          ...Buffer.concat(body)
            .toString()
            .matchAll(/<ETag>"(\w+)"<\/ETag>/g),
        ];
        const right = parts.every(
          (p, i) => named[i]?.[1] === createHash("md5").update(p).digest("hex"),
        );
        if (!right || named.length !== parts.length) return a.end("<Error/>");
        held.set(name, Buffer.concat(parts));
        return a.end("<CompleteMultipartUploadResult/>");
      }
      const from = q.headers["x-amz-copy-source"];
      if (q.method === "PUT" && from) {
        const source = held.get(decodeURIComponent(from.slice("/bucket/".length)));
        if (!source) return a.writeHead(404).end();
        held.set(name, source);
        return a.end("<CopyObjectResult/>");
      }
      if (q.method === "PUT") held.set(name, Buffer.concat(body));
      else if (q.method === "DELETE") held.delete(name);
      else if (!held.has(name)) return a.writeHead(404).end();
      else {
        const whole = held.get(name);
        const [, from, to] = q.headers.range?.match(/bytes=(\d+)-(\d+)/) ?? [];
        if (from === undefined) return a.end(whole);
        seen.push(`RANGE ${name} ${from}-${to}`);
        if (Number(from) >= whole.length) return a.writeHead(416).end();
        return a.writeHead(206).end(whole.subarray(Number(from), Number(to) + 1));
      }
      a.end();
    });
  });
  await new Promise((done_) => server.listen(0, "127.0.0.1", done_));
  const at = `http://127.0.0.1:${server.address().port}`;
  const env = {
    MICROVM_STORE: "s3://bucket/fleet",
    MICROVM_S3_ENDPOINT: at,
    AWS_REGION: "eu-west-3",
    AWS_EC2_METADATA_SERVICE_ENDPOINT: at,
  };
  const words = Object.entries(env).map(([n, v]) => `${n}=${v}`);
  // Not the blocking kind: the store answers from this process.
  const run = async (...args) => {
    const all = [
      "env",
      `MICROVM_HOME=${process.env.MICROVM_HOME}`,
      ...words,
      process.env.MICROVM_BIN,
    ];
    return (await promisify(execFile)("sudo", [...all, ...args])).stdout;
  };
  const close = () => {
    server.close();
    server.closeAllConnections();
  };
  return { held, seen, late, at, env: words.join(" "), run, close, settings: env };
};
await step(
  "templates published to an object store, and brought back",
  async () => {
    const store = await objectStore();
    await ends(await build("shared-one", [{ type: "RUN", args: ["echo built"] }]));
    // Keys that ran out on the way are asked for again, once.
    store.late.left = 1;
    await store.run("publish", "shared-one");
    assert.equal(store.late.left, 0);
    assert.deepEqual([...store.held.keys()], ["fleet/templates/shared-one.tar.gz"]);
    assert.ok(store.seen.includes("PUT /latest/api/token"), "keys from the machine's metadata");
    await store.run("images", "--remove", "shared-one");
    await assert.rejects(Sandbox.create("shared-one"), /shared-one/);
    await store.run("fetch", "shared-one");
    assert.match(await store.run("images"), /shared-one/);
    await assert.rejects(store.run("fetch", "never-published"), /no template/);
    // The server brings it by itself when a sandbox asks for it.
    await store.run("images", "--remove", "shared-one");
    await restart(store.env);
    const from = await Sandbox.create("shared-one", { timeoutMs: 60_000 });
    assert.equal((await from.commands.run("echo here")).stdout, "here\n");
    await from.kill();
    // Google's, with the token its metadata gives.
    const google = [`MICROVM_STORE=gs://bucket/g`, `MICROVM_S3_ENDPOINT=${store.at}`];
    google.push(
      `GCE_METADATA_HOST=${store.at.slice("http://".length)}`,
      `MICROVM_HOME=${process.env.MICROVM_HOME}`,
    );
    await promisify(execFile)("sudo", [
      "env",
      ...google,
      process.env.MICROVM_BIN,
      "publish",
      "shared-one",
    ]);
    assert.ok(store.held.has("g/templates/shared-one.tar.gz"));
    store.close();
    await restart("");
  },
  90_000,
);
await step(
  "keys of a container or of a role, and an object sent in parts",
  async () => {
    const store = await objectStore();
    const home = process.env.MICROVM_HOME;
    writeFileSync("/tmp/account-token", "account.token+1\n");
    writeFileSync("/tmp/pod-token", "pod-token\n");
    const ways = {
      role: {
        AWS_WEB_IDENTITY_TOKEN_FILE: "/tmp/account-token",
        AWS_ROLE_ARN: "arn:aws:iam::1:role/fleet",
        AWS_ENDPOINT_URL_STS: store.at,
      },
      container: {
        AWS_CONTAINER_CREDENTIALS_FULL_URI: `${store.at}/container-keys`,
        AWS_CONTAINER_AUTHORIZATION_TOKEN_FILE: "/tmp/pod-token",
      },
    };
    const publish = async (way) => {
      const all = { ...store.settings, ...way, MICROVM_HOME: home, MICROVM_S3_PART_BYTES: "64" };
      // No metadata of a machine here, so that only the other way can give keys.
      all.AWS_EC2_METADATA_SERVICE_ENDPOINT = "http://127.0.0.1:1";
      const words = Object.entries(all).map(([n, v]) => `${n}=${v}`);
      await promisify(execFile)("sudo", [
        "env",
        ...words,
        process.env.MICROVM_BIN,
        "publish",
        "shared-one",
      ]);
    };
    for (const [name, way] of Object.entries(ways)) {
      store.held.clear();
      store.seen.length = 0;
      await publish(way);
      const sent = store.held.get("fleet/templates/shared-one.tar.gz");
      assert.ok(sent?.length > 64, name);
      const parts = store.seen.filter((s) => s.includes("partNumber="));
      assert.equal(parts.length, Math.ceil(sent.length / 64), name);
    }
    // What came together from its parts is the image.
    await store.run("images", "--remove", "shared-one");
    await store.run("fetch", "shared-one");
    assert.match(await store.run("images"), /shared-one/);
    // Half a pair of keys is a mistake, not a reason to look elsewhere.
    await assert.rejects(publish({ AWS_ACCESS_KEY_ID: "ASIAFAKE" }), /set together/);
    await assert.rejects(publish({ AWS_EC2_METADATA_DISABLED: "true" }), /metadata is turned off/);
    // Keys are not asked of another machine without TLS.
    await assert.rejects(
      publish({ AWS_CONTAINER_CREDENTIALS_FULL_URI: "http://192.0.2.1/keys" }),
      /without TLS/,
    );
    store.close();
  },
  90_000,
);
await step(
  "volumes and buckets of an object store are folders, fetched as they are read",
  async () => {
    const store = await objectStore();
    await restart(
      `${store.env} MICROVM_VOLUME_STORE=s3://bucket/vols MICROVM_S3_MOUNTS_ALLOW_PRIVATE=1`,
    );
    const text = (key) => store.held.get(key)?.toString();
    const put = (key, value) => store.held.set(`vols/local/cloud-data/${key}`, Buffer.from(value));
    put("from/cloud.txt", "cloud");
    const big = randomBytes(9 * 1024 * 1024);
    put("big", big);
    put("../../escape", "no");
    const volume = await Volume.create("cloud-data");
    assert.equal(await volume.readFile("/from/cloud.txt"), "cloud");
    await volume.writeFile("/made.txt", "here");
    assert.equal(text("vols/local/cloud-data/made.txt"), "here");

    store.seen.length = 0;
    const holder = await Sandbox.create("base", {
      timeoutMs: 120_000,
      volumeMounts: { "/data": volume },
    });
    const run = async (words) =>
      (
        await holder.commands.run(words).catch((e) => {
          throw new Error(`${words}: ${e.stderr}`);
        })
      ).stdout;
    const got = () => store.seen.filter((s) => s.includes("/big"));
    // Nothing of a file is fetched before it is read, and then only what is. A
    // mount that writes asks for its mode and owner, which fetches none of it.
    assert.equal(
      await run("stat -c %s /data/big; ls /data"),
      `${big.length}\nbig\nfrom\nmade.txt\n`,
    );
    assert.deepEqual(
      got().filter((s) => !s.startsWith("HEAD ")),
      [],
    );
    const hash = createHash("sha256")
      .update(big.subarray(5 << 20, (5 << 20) + 4096))
      .digest("hex");
    assert.equal(
      await run("dd if=/data/big bs=4096 skip=1280 count=1 status=none | sha256sum"),
      `${hash}  -\n`,
    );
    assert.ok(
      got().some((s) => s.startsWith("RANGE ") && !s.includes(" 0-")),
      got().join(),
    );
    assert.ok(!got().some((s) => s.startsWith("RANGE ") && s.includes(" 0-")), got().join());
    const whole = createHash("sha256").update(big).digest("hex");
    assert.equal(await run("sha256sum </data/big"), `${whole}  -\n`);
    // What another writes is seen by the machine that runs.
    put("late.txt", "later");
    await pause(1500);
    assert.equal(await run("cat /data/late.txt /data/from/cloud.txt"), "latercloud");
    // What the machine writes is in the store once the file is closed.
    await run("printf from-the-guest >/data/guest.txt");
    assert.equal(text("vols/local/cloud-data/guest.txt"), "from-the-guest");
    await run("printf +more >>/data/guest.txt && rm /data/made.txt");
    assert.equal(text("vols/local/cloud-data/guest.txt"), "from-the-guest+more");
    assert.equal(text("vols/local/cloud-data/made.txt"), undefined);
    assert.equal(await volume.readFile("/guest.txt"), "from-the-guest+more");
    // Folders: an empty one is kept by an object that stands for it.
    await run("mkdir /data/d && printf a >/data/d/f && mv /data/d/f /data/d/g");
    assert.equal(text("vols/local/cloud-data/d/g"), "a");
    assert.equal(text("vols/local/cloud-data/d/f"), undefined);
    await run("rm /data/d/g");
    assert.equal(await run("ls -d /data/d && ls /data/d"), "/data/d\n");
    await run("rmdir /data/d");
    assert.ok(![...store.held.keys()].some((k) => k.startsWith("vols/local/cloud-data/d/")));
    // `mv` of a folder copies it, file by file.
    await run("mkdir /data/e && printf b >/data/e/f && mv /data/e /data/h");
    assert.equal(text("vols/local/cloud-data/h/f"), "b");
    assert.equal(text("vols/local/cloud-data/e/f"), undefined);
    await assert.rejects(holder.commands.run("ln -s /etc/hostname /data/link"));
    await assert.rejects(Volume.destroy(volume.volumeId), /has the volume/);
    // As envd: a network mount is watched only when that is asked for.
    await assert.rejects(
      holder.files.watchDir("/data", () => {}),
      /network mount; set allowNetworkMounts/,
    );
    await (await holder.files.watchDir("/data", () => {}, { allowNetworkMounts: true })).stop();
    // /init mounts a volume in a sandbox that runs already.
    const late = await Sandbox.create("base", { timeoutMs: 60_000 });
    const inside = { ...to(late, 49983), "X-Access-Token": late.envdAccessToken, ...user };
    const wanted = { volumeMounts: [{ path: "/later", name: volume.name }] };
    assert.equal((await api("POST", ...own("/init", inside), wanted)).status, 204);
    assert.equal((await late.commands.run("cat /later/guest.txt")).stdout, "from-the-guest+more");
    const told = (await api("GET", `/sandboxes/${late.sandboxId}`, user)).json.volumeMounts;
    assert.deepEqual(told, [{ name: volume.name, path: "/later" }]);
    // The same again changes nothing; another volume there is refused.
    assert.equal((await api("POST", ...own("/init", inside), wanted)).status, 204);
    const { volumeID } = (await api("POST", "/volumes", user, { name: "other" })).json;
    const clash = { volumeMounts: [{ path: "/later", name: "other" }] };
    assert.equal((await api("POST", ...own("/init", inside), clash)).status, 409);
    await api("DELETE", `/volumes/${volumeID}`, user);
    await late.kill();
    // After a pause it is mounted again.
    await holder.pause();
    const back = await Sandbox.connect(holder.sandboxId);
    assert.equal((await back.commands.run("cat /data/guest.txt")).stdout, "from-the-guest+more");
    await back.kill();
    await Volume.destroy(volume.volumeId);
    assert.ok(![...store.held.keys()].some((k) => k.startsWith("vols/local/cloud-data/from")));

    const mount = (mode, headers = user) =>
      api("POST", "/sandboxes", headers, {
        templateID: "base",
        timeout: 60,
        vmonS3Mounts: [{ bucket: "bucket", prefix: `${mode}-set`, path: "/mnt/set", mode }],
      });
    for (const mode of ["ro", "overlay", "writeback"]) {
      store.held.set(`${mode}-set/in.txt`, Buffer.from("in"));
      const made = await mount(mode);
      assert.equal(made.status, 201, made.text);
      const box = await Sandbox.connect(made.json.sandboxID);
      const sh = async (words) => (await box.commands.run(words)).stdout;
      assert.equal(await sh("cat /mnt/set/in.txt"), "in");
      if (mode === "ro") {
        await assert.rejects(sh("printf out >/mnt/set/out.txt"), /exit status/);
        await assert.rejects(sh("rm /mnt/set/in.txt"), /exit status/);
      } else {
        await sh("printf out >/mnt/set/out.txt && rm /mnt/set/in.txt");
        assert.equal(await sh("ls /mnt/set && cat /mnt/set/out.txt"), "out.txt\nout");
        await box.pause();
        await Sandbox.connect(made.json.sandboxID);
        assert.equal(await sh("ls /mnt/set && cat /mnt/set/out.txt"), "out.txt\nout");
      }
      const written = mode === "writeback";
      assert.equal(text(`${mode}-set/out.txt`), written ? "out" : undefined, mode);
      assert.equal(text(`${mode}-set/in.txt`), written ? undefined : "in", mode);
      await box.kill();
    }
    // vibemon's form: a uri with an endpoint, a region and keys of the asker's
    // own, given in the request or kept as a secret.
    const credentials = {
      accessKeyId: "ASIAFAKE",
      secretAccessKey: "made-up-secret",
      sessionToken: "made-up-session",
    };
    store.held.set("own-set/in.txt", Buffer.from("own"));
    const ownMount = (more) =>
      api("POST", "/sandboxes", user, {
        templateID: "base",
        timeout: 60,
        vmonS3Mounts: [
          {
            path: "/mnt/own",
            uri: "s3://bucket/own-set",
            endpoint: `${store.at}/`,
            region: "eu-west-3",
            ...more,
          },
        ],
      });
    const value = JSON.stringify(credentials);
    assert.equal((await api("POST", "/secrets", user, { name: "bucket-keys", value })).status, 201);
    for (const more of [{ credentials }, { credentialsSecret: "bucket-keys" }]) {
      const made = await ownMount(more);
      assert.equal(made.status, 201, made.text);
      const box = await Sandbox.connect(made.json.sandboxID);
      assert.equal((await box.commands.run("cat /mnt/own/in.txt")).stdout, "own");
      await box.kill();
    }
    for (const [more, message] of [
      [{ mode: "rw" }, 'vmonS3Mounts mode "rw" must be one of ro, overlay, writeback'],
      [
        { credentials, credentialsSecret: "bucket-keys" },
        "vmonS3Mounts items take credentials or credentialsSecret, not both",
      ],
      [
        { credentials: { accessKeyId: "a" } },
        "vmonS3Mounts credentials need accessKeyId and secretAccessKey",
      ],
      [{ credentialsSecret: "nosuch" }, "vmonS3Mounts credentialsSecret 'nosuch' not found"],
      [{ endpoint: "ftp://x" }, 'vmonS3Mounts endpoint "ftp://x" must be an http(s) URL'],
    ]) {
      const got = await ownMount(more);
      assert.deepEqual([got.status, got.json.message], [400, message]);
    }
    await api("DELETE", "/secrets/bucket-keys");
    // The keys are the operator's, so a team cannot.
    const team = { "X-API-KEY": cli("team", "key", cli("team", "create", "mounters"), "ci") };
    assert.equal((await mount("ro", team)).status, 400);
    store.close();
    await restart("");
  },
  90_000,
);
await step("who reaches a sandbox's ports without a key is the owner's setting", async () => {
  // A server in the sandbox, asked by the sandbox's address with no token or key.
  const reach = async (box) => {
    await box.commands.run("python3 -m http.server 8000", { background: true });
    for (let i = 0; ; i++) {
      const got = await fetch(`${url}/sandboxes/${box.sandboxId}/ports/8000/`);
      if (got.status !== 502 || i === 50) return got.status;
      await pause(100);
    }
  };
  const make = (allowPublicTraffic) =>
    Sandbox.create("base", {
      timeoutMs: 60_000,
      ...(allowPublicTraffic === undefined ? {} : { network: { allowPublicTraffic } }),
    });
  const seen = async () => {
    const boxes = [await make(), await make(true), await make(false)];
    const statuses = await Promise.all(boxes.map(reach));
    await Promise.all(boxes.map((box) => box.kill()));
    return statuses;
  };
  assert.deepEqual(await seen(), [403, 200, 403]);
  await restart("MICROVM_PUBLIC_PORTS=true");
  assert.deepEqual(await seen(), [200, 200, 403]);
  await restart("", "--public-ports");
  assert.deepEqual(await seen(), [200, 200, 403]);
  await restart("");
});
await step("an image with an init system has it as its first process", async () => {
  // Stands for systemd: it notes who it is, says it is up, and reaps.
  const script =
    "#!/bin/sh\necho $$ >/tmp/fake-init.pid\ntouch /tmp/fake-init.up\nwhile :; do sleep 0.2; done\n";
  writeFileSync("/tmp/fake-init", script, { mode: 0o755 });
  try {
    const box = await Sandbox.create("base", { timeoutMs: 60_000 });
    const run = async (words) => (await box.commands.run(words)).stdout;
    assert.match(await run("tr '\\0' ' ' </proc/1/cmdline"), /\/tmp\/fake-init $/);
    assert.equal(await run("cat /tmp/fake-init.pid"), "1\n");
    // The guest program serves beside it, and freezing leaves the init running.
    assert.equal(await run("echo $((6 * 7))"), "42\n");
    const inside = { ...to(box, 49983), "X-Access-Token": box.envdAccessToken };
    await box.commands.run("sleep 30", { background: true });
    const stopped = () => run("ps -o stat= -C sleep | grep -c '^T' || true");
    assert.equal((await api("POST", ...own("/freeze", inside))).status, 204);
    assert.notEqual(await stopped(), "0\n");
    assert.match(await run("ps -o stat= -p 1"), /^[SR]/);
    assert.equal((await api("POST", ...own("/unfreeze", inside))).status, 204);
    assert.equal(await stopped(), "0\n");
    assert.equal(await run("echo back"), "back\n");
    await box.kill();
  } finally {
    execSync("sudo rm -f /tmp/fake-init /tmp/fake-init.up /tmp/fake-init.pid");
  }
});
await step("an idle machine gives back memory, and has it again for work", async () => {
  const run = (words) =>
    execSync(
      `sudo env MICROVM_HOME=${process.env.MICROVM_HOME} MV_GUEST=${process.env.MV_GUEST} MICROVM_KERNEL=/bin/true MV_BALLOON=/tmp/balloon ${process.env.MICROVM_BIN} ${words}`,
      { encoding: "utf8" },
    );
  const sizes = () =>
    execSync("cat /tmp/balloon 2>/dev/null || true", { encoding: "utf8" })
      .split("\n")
      .filter(Boolean)
      .map(Number);
  execSync("sudo rm -f /tmp/balloon");
  // More than the test machine uses, which is what the stand-in's guest reports.
  run("start saver --memory 65536 --mem-target-mib 32768 --dir /tmp");
  try {
    for (let i = 0; i < 40 && sizes().length < 2; i++) await pause(500);
    const [whole, shrunk] = sizes();
    assert.equal(whole, 65536);
    assert.ok(shrunk >= 32768 && shrunk < 65536, `${sizes()}`);
    run("exec saver -- true");
    assert.equal(sizes().at(-1), 65536);
    assert.throws(
      () => run("start other --memory 512 --mem-target 512 --dir /tmp 2>&1"),
      (e) => /less than --memory/.test(e.stdout),
    );
  } finally {
    run("stop saver");
    execSync("sudo rm -f /tmp/balloon");
  }
});
await step("the places of mounts are checked as vibemon checks them", async () => {
  const refused = async (more, message) => {
    const got = await api("POST", "/sandboxes", user, { templateID: "base", ...more });
    assert.equal(got.status, 400, got.text);
    assert.equal(got.json.message, message);
  };
  const at = (...paths) => ({ volumeMounts: paths.map((path) => ({ name: "v", path })) });
  for (const path of ["data", "/", "/a/", "/a//b", "/a/../b"]) {
    await refused(at(path), `volume mount path "${path}" must be absolute and clean`);
  }
  await refused(at("/a", "/a"), "duplicate volume mount path /a");
  const bucket = (path) => ({ bucket: "b", prefix: "", path, mode: "ro" });
  await refused(
    { ...at("/a"), vmonS3Mounts: [bucket("/a/b")] },
    "vmonS3Mounts path /a/b overlaps mount path /a",
  );
  await refused(
    { vmonS3Mounts: Array.from({ length: 9 }, (_, i) => bucket(`/b${i}`)) },
    "at most 8 vmonS3Mounts are supported",
  );
});
await step("a name in use gets one more snapshot, and the earlier tags keep theirs", async () => {
  // The stand-in has no memory to keep: what each snapshot holds is told by the
  // network rules that were the machine's when it was taken.
  const from = await Sandbox.create("base", {
    timeoutMs: 120_000,
    network: { denyOut: ["10.0.0.0/24"] },
  });
  const words = ["one", "two", "three", "four", "five"];
  const take = async (word, name) => {
    const denyOut = [`10.0.${words.indexOf(word) + 1}.0/24`];
    const at = `/sandboxes/${from.sandboxId}`;
    assert.equal((await api("PUT", `${at}/network`, user, { denyOut })).status, 204);
    const r = await api("POST", `${at}/snapshots`, user, { name });
    assert.equal(r.status, 201, r.text);
    return r.json.snapshotID;
  };
  const held = async (template) => {
    const made = await Sandbox.create(template, { timeoutMs: 60_000 });
    const { network } = await made.getInfo();
    await made.kill();
    return words[Number(network.denyOut[0].split(".")[2]) - 1];
  };
  // No default one yet: the name alone is the newest.
  await take("one", "twice:v1");
  await take("two", "twice:v2");
  assert.equal(await held("twice"), "two");
  // With one, another tag leaves the name to it.
  assert.equal(await take("three", "twice"), `local/twice:default`);
  await take("four", "twice:v4");
  for (const [template, words] of [
    ["twice:v1", "one"],
    ["twice:v2", "two"],
    ["twice", "three"],
    ["twice:v4", "four"],
  ]) {
    assert.equal(await held(template), words, template);
  }
  // Under the default tag again, the other tags still have theirs.
  await take("five", "twice");
  assert.equal(await held("twice"), "five");
  assert.equal(await held("twice:v4"), "four");
  // One entry, with every name, known by the newest.
  const { json } = await api("GET", "/snapshots?limit=100", user);
  const listed = json.filter(
    (s) => s.snapshotID.includes("twice") || s.snapshotID.includes("snap-was"),
  );
  assert.equal(listed.length, 1, JSON.stringify(listed));
  assert.equal(listed[0].snapshotID, `local/twice:default`);
  assert.deepEqual(
    listed[0].names.toSorted(),
    ["default", "v1", "v2", "v4"].map((tag) => `local/twice:${tag}`),
  );
  await from.kill();
  // And all of them go with the template.
  assert.equal((await api("DELETE", "/templates/twice", user)).status, 204);
  execSync(`sudo sh -c '! ls ${process.env.MICROVM_HOME}/snapshots | grep -q snap-was'`);
});
await step("the process that runs a machine has the limits of vibemon's jail", async () => {
  // The server is given more leave than a machine's process is to keep, and
  // what it starts has the same.
  execSync(
    "for p in $(pgrep -f 'microvm serve'); do sudo prlimit --pid=$p --nofile=4096:4096 --core=unlimited:unlimited --fsize=1099511627776:unlimited --nproc=20000:40000; done",
  );
  const made = await Sandbox.create("base", { timeoutMs: 60_000 });
  const pid = execSync(`pgrep -f 'hold ${made.sandboxId}$'`).toString().split("\n")[0];
  const limits = execSync(`sudo cat /proc/${pid}/limits`).toString();
  const of = (name) =>
    limits
      .split("\n")
      .find((line) => line.startsWith(name))
      .slice(name.length)
      .trim()
      .split(/\s+/)
      .slice(0, 2);
  assert.deepEqual(of("Max open files"), ["1024", "1024"]);
  assert.deepEqual(of("Max core file size"), ["0", "0"]);
  assert.deepEqual(of("Max file size"), ["1099511627776", "1099511627776"]);
  assert.deepEqual(of("Max processes"), ["20000", "20000"]);
  await made.kill();
});
await step("a snapshot of the disk alone is an image", async () => {
  const from = await Sandbox.create("base", { timeoutMs: 60_000 });
  const path = `/sandboxes/${from.sandboxId}`;
  const kept = await api("POST", `${path}/snapshots`, user, { name: "disk-only", memory: false });
  assert.equal(kept.status, 201, kept.text);
  const home = process.env.MICROVM_HOME;
  execSync(`sudo test -f ${home}/images/disk-only/disk -a ! -e ${home}/snapshots/disk-only`);
  // It is listed with the snapshots, by its sandbox and by its name.
  const listed = async (query) =>
    (await api("GET", `/snapshots?${query}`)).json.map((s) => s.snapshotID);
  // TEAM/NAME:TAG for a named one, and the id with the tag for one without a name.
  const full = (name) => `local/${name}:default`;
  assert.deepEqual(
    [kept.json.snapshotID, kept.json.names],
    [full("disk-only"), [full("disk-only")]],
  );
  assert.deepEqual(await listed(`sandboxID=${from.sandboxId}`), [full("disk-only")]);
  assert.deepEqual(await listed("name=disk-only"), [full("disk-only")]);
  assert.deepEqual(await listed(`name=${encodeURIComponent("local/disk-only:default")}`), [
    full("disk-only"),
  ]);
  assert.deepEqual(await listed("sandboxID=sbx-none"), []);
  assert.equal((await api("GET", "/snapshots?name=no%20such.name")).status, 400);
  const unnamed = await api("POST", `${path}/snapshots`, user, {});
  assert.deepEqual(unnamed.json.names, []);
  // Newest first; a name in use takes the new snapshot and comes to the front.
  const take = async (name) => {
    const made = await api("POST", `${path}/snapshots`, user, name ? { name } : {});
    assert.equal(made.status, 201, made.text);
    return made.json.snapshotID;
  };
  await from.commands.run("echo one >/tmp/mark");
  await take("kept");
  const later = await take();
  assert.deepEqual((await listed(`sandboxID=${from.sandboxId}`)).slice(0, 2), [
    later,
    full("kept"),
  ]);
  await from.commands.run("echo two >/tmp/mark");
  await take("kept");
  assert.deepEqual((await listed(`sandboxID=${from.sandboxId}`)).slice(0, 2), [
    full("kept"),
    later,
  ]);
  const again = await Sandbox.create(full("kept"), { timeoutMs: 60_000 });
  assert.equal((await again.commands.run("cat /tmp/mark")).stdout, "two\n");
  await again.kill();
  cli("forget", "kept");
  cli("forget", later.split(":")[0]);
  assert.deepEqual(
    (await listed(`sandboxID=${from.sandboxId}`)).sort(),
    [full("disk-only"), unnamed.json.snapshotID].sort(),
  );
  assert.equal((await api("DELETE", `/templates/${unnamed.json.snapshotID}`, user)).status, 204);
  const next = await Sandbox.create("disk-only", { timeoutMs: 60_000 });
  assert.equal((await next.commands.run("echo afresh")).stdout, "afresh\n");
  await assert.rejects(async () => cli("snapshot", from.sandboxId, "disk-only", "--disk-only"));
  cli("snapshot", from.sandboxId, "disk-too", "--disk-only");
  assert.match(cli("images"), /disk-too {2}the disk of/);
  await next.kill();
  await from.kill();
  // Another team may give its own snapshot that name; each starts its own.
  const team = cli("team", "create", "delta");
  const headers = { "X-API-KEY": cli("team", "key", team, "ci") };
  const own = await api("POST", "/sandboxes", headers, { templateID: "base" });
  assert.equal(own.status, 201, own.text);
  const at = `/sandboxes/${own.json.sandboxID}`;
  const body = { name: "disk-only", memory: false };
  const theirs = await api("POST", `${at}/snapshots`, headers, body);
  assert.deepEqual([theirs.status, theirs.json.snapshotID], [201, "delta/disk-only:default"]);
  const seen = (await api("GET", "/snapshots?name=disk-only", headers)).json;
  assert.deepEqual(
    seen.map((s) => s.snapshotID),
    ["delta/disk-only:default"],
  );
  assert.deepEqual(await listed("name=disk-only"), [full("disk-only")]);
  const started = await api("POST", "/sandboxes", headers, { templateID: "disk-only" });
  assert.equal(started.status, 201, started.text);
  for (const id of [own.json.sandboxID, started.json.sandboxID])
    await api("DELETE", `/sandboxes/${id}`, headers);
  assert.equal((await api("DELETE", "/templates/disk-only", headers)).status, 204);
  assert.deepEqual(await listed("name=disk-only"), [full("disk-only")]);
});
await step("an image for a firmware is told how it is made by its service", async () => {
  // standin/vm.c runs the guest program as its service would; kernel/try-uefi.sh
  // boots a real one.
  const dir = `${process.env.MICROVM_HOME}/images/firmware`;
  execSync(`sudo mkdir -p ${dir} && sudo truncate -s 8M ${dir}/disk`);
  execSync(`echo '{"uefi":true,"user":"user"}' | sudo tee ${dir}/about.json >/dev/null`);
  const box = await Sandbox.create("firmware", { timeoutMs: 60_000 });
  assert.equal((await box.commands.run("echo through")).stdout, "through\n");
  await box.files.write("/tmp/fw", "kept");
  assert.equal(await box.files.read("/tmp/fw"), "kept");
  await box.kill();
  const ask = ["start", "no-fw", "--image", "disk-only", "--boot-mode", "uefi"];
  await assert.rejects(async () => cli(...ask), /not built with --boot-mode uefi/);
  await assert.rejects(async () => cli("start", "no-fw", "--boot-mode", "bios"), /linux or uefi/);
});
await step("a command left running is gone back to, given input, and left again", async () => {
  const box = await Sandbox.create("firmware", { timeoutMs: 60_000 });
  const run = (input, ...args) =>
    execFileSync(
      "sudo",
      ["env", `MICROVM_HOME=${process.env.MICROVM_HOME}`, process.env.MICROVM_BIN, ...args],
      { input, encoding: "utf8", timeout: 20_000 },
    );
  const program = "read a; echo one $a; read b; echo two $b; exit 7";
  const id = run(
    "",
    "exec",
    box.sandboxId,
    "--detach",
    "--input",
    "--",
    "sh",
    "-c",
    program,
  ).trim();
  // Ctrl-] leaves it, after what came before was given to it.
  assert.equal(run("first\n\x1d", "attach", box.sandboxId, id), "");
  await pause(300);
  let said;
  try {
    run("second\n", "attach", box.sandboxId, id);
  } catch (e) {
    said = e;
  }
  assert.equal(said?.status, 7, String(said));
  assert.equal(said.stdout, "one first\ntwo second\n");
  await box.kill();
});
await step("every file that is built into the program comes out whole", async () => {
  const entry = (which) => execFileSync(process.env.MICROVM_BIN, ["built-in", String(which)]);
  const top = process.env.MICROVM_BIN.replace(/[^/]*$/, "");
  const files = [
    "page/page.html",
    "page/page.js",
    "page/page.css",
    "template/code-interpreter.Dockerfile",
  ];
  files.push("template/tls.py", null, "template/uefi.sh", "template/desktop.Dockerfile");
  files.push("template/cuda.Dockerfile", "template/gpu-check.py");
  for (const [which, file] of files.entries()) {
    const got = entry(which);
    if (file) assert.ok(got.equals(readFileSync(top + file)), `entry ${which} is not ${file}`);
    else assert.equal(Buffer.from(got.toString(), "base64").readUInt16BE(0), 0x1f8b);
  }
  assert.equal(entry(files.length).length, 0);
});
await step("a sandbox paused to the store is gone here, and taken up from it", async () => {
  const store = await objectStore();
  const home = process.env.MICROVM_HOME;
  const more = [`MV_GUEST=${process.env.MV_GUEST}`, "MICROVM_KERNEL=/bin/true"];
  const run = (...args) =>
    promisify(execFile)("sudo", [
      "env",
      `MICROVM_HOME=${home}`,
      ...store.env.split(" "),
      ...more,
      process.env.MICROVM_BIN,
      ...args,
    ]);
  const box = await Sandbox.create("firmware", { timeoutMs: 60_000 });
  const disk = `${home}/machines/${box.sandboxId}/disk`;
  execSync(`printf what-was-written | sudo dd of=${disk} conv=notrunc status=none`);
  await run("pause", box.sandboxId, "--to-store");
  assert.ok(store.held.has(`fleet/paused/${box.sandboxId}.tar.gz`), [...store.held.keys()].join());
  execSync(`sudo test ! -e ${home}/machines/${box.sandboxId}`);
  await assert.rejects(run("resume", "no-such", "--from-store"), /no paused machine/);
  await run("resume", box.sandboxId, "--from-store");
  assert.equal(execSync(`sudo head -c 16 ${disk}`).toString(), "what-was-written");
  assert.ok(!store.held.has(`fleet/paused/${box.sandboxId}.tar.gz`), "one machine, twice");
  const back = await Sandbox.connect(box.sandboxId);
  assert.equal((await back.commands.run("echo back")).stdout, "back\n");
  const points = (await api("GET", "/teams/local/metrics")).json;
  assert.ok(points.length >= 2 && points.at(-1).concurrentSandboxes >= 1, JSON.stringify(points));
  const rate = await api("GET", "/teams/local/metrics/max?metric=sandbox_start_rate");
  assert.ok(rate.json.value > 0, rate.text);
  // A window is cut into steps of at least 5 s; an empty one holds one point.
  const old = (await api("GET", "/teams/local/metrics?start=1&end=2")).json;
  assert.deepEqual([old.length, old[0].timestampUnix, old[0].concurrentSandboxes], [1, 1, 0]);
  const long = (await api("GET", "/teams/local/metrics")).json;
  assert.equal(long[1].timestampUnix - long[0].timestampUnix, 12);
  assert.equal((await api("GET", "/teams/local/metrics?start=5&end=2")).status, 400);
  assert.equal((await api("GET", "/teams/local/metrics/max?metric=bogus")).status, 400);
  assert.equal((await api("GET", "/teams/another/metrics")).status, 403);
  await back.kill();
  store.close();
});
await step(
  "copies of a running sandbox are made at once, up to what the team may run",
  async () => {
    const box = await Sandbox.create("base", { timeoutMs: 300_000 });
    const fork = (count) =>
      api("POST", `/sandboxes/${box.sandboxId}/fork`, user, { count, timeout: 300 });
    // 100 run at once at most, and the one that is copied is one of them.
    assert.equal((await fork(101)).status, 400);
    assert.equal((await fork(100)).status, 400);
    // Those for which there is room are made; each of the others says why not.
    const running = (await api("GET", "/sandboxes")).json.length;
    const made = await fork(99);
    assert.equal(made.status, 201, made.text.slice(0, 300));
    assert.equal(made.json.length, 99);
    const ids = made.json.map((x) => x.sandbox?.sandboxID).filter(Boolean);
    assert.equal(new Set(ids).size, 100 - running, made.text.slice(0, 300));
    for (const one of made.json.filter((x) => !x.sandbox)) {
      assert.equal(one.error.error_code, "sandbox_concurrency_limit");
    }
    for (const id of [...ids, box.sandboxId]) {
      assert.equal((await api("DELETE", `/sandboxes/${id}`)).status, 204);
    }
  },
  240_000,
);
await step("a terminal that is gone back to has its size, also when it changes", async () => {
  const box = await Sandbox.create("base", { timeoutMs: 60_000 });
  const home = `MICROVM_HOME=${process.env.MICROVM_HOME}`;
  const words = ["env", home, process.env.MICROVM_BIN];
  const program = "stty size; read a; stty size; echo got $a";
  const started = execFileSync(
    "sudo",
    [...words, "exec", box.sandboxId, "--detach", "--terminal", "--", "sh", "-c", program],
    { encoding: "utf8" },
  );
  // A real terminal of our own: its size is set and changed under the client.
  const script = `
import fcntl, os, pty, select, struct, sys, termios, time
def attach(rows, cols, until, then):
    pid, fd = pty.fork()
    if pid == 0:
        os.execvp("sudo", ["sudo"] + sys.argv[1:])
    size = lambda r, c: fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", r, c, 0, 0))
    size(rows, cols)
    seen = b""
    def read(wanted):
        nonlocal seen
        end = time.time() + 15
        while wanted not in seen:
            assert time.time() < end, seen
            if select.select([fd], [], [], 0.1)[0]:
                try:
                    seen += os.read(fd, 4096)
                except OSError:
                    break
        assert wanted in seen, seen
    read(until)
    then(size, fd)
    end = time.time() + 15
    while time.time() < end:
        done, status = os.waitpid(pid, os.WNOHANG)
        if select.select([fd], [], [], 0.1)[0]:
            try:
                seen += os.read(fd, 4096)
                continue
            except OSError:
                pass
        if done:
            return os.waitstatus_to_exitcode(status), seen
    raise SystemExit("it did not end: " + repr(seen))
def widen_and_leave(size, fd):
    time.sleep(0.5)
    size(40, 120)
    time.sleep(0.7)
    os.write(fd, b"\\x1d")
def answer(size, fd):
    time.sleep(0.7)
    os.write(fd, b"x\\r")
assert attach(30, 100, b"24 80", widen_and_leave)[0] == 0
code, seen = attach(50, 132, b"24 80", answer)
assert code == 0 and b"50 132" in seen and b"got x" in seen, (code, seen)
print("ok")
`;
  const args = [...words, "attach", box.sandboxId, started.trim()];
  assert.equal(execFileSync("python3", ["-c", script, ...args], { encoding: "utf8" }), "ok\n");
  await box.kill();
});
await step(
  "server disk-only pauses support lazy reads, full hydration and failed uploads",
  async () => {
    const sh = async (line) => (await promisify(execFile)("sudo", ["sh", "-c", line])).stdout;
    for (const mode of ["lazy", "eager", "denied"]) {
      const store = await objectStore({ denyPaused: mode === "denied" });
      try {
        await restart(
          `${store.env} MICROVM_LAZY_FILL=0 VMON_LAZY_RESUME=true`,
          mode === "eager" ? "--lazy-resume false" : "",
        );
        const box = await Sandbox.create("firmware", { timeoutMs: 120_000 });
        try {
          const dir = `${process.env.MICROVM_HOME}/machines/${box.sandboxId}`;
          const at = `/sandboxes/${box.sandboxId}`;
          await sh(`truncate -s 8M ${dir}/disk`);
          for (const block of [0, 1024]) {
            await sh(
              `head -c 4096 /dev/zero | tr '\\0' A | dd of=${dir}/disk bs=4096 seek=${block} conv=notrunc status=none`,
            );
          }
          const paused = await api("POST", `${at}/pause`, user, { memory: false });
          assert.equal(paused.status, 204, paused.text);
          let object;
          if (mode === "denied") {
            assert.ok(store.seen.some((line) => line.includes("/fleet/paused/")));
            await sh(`test ! -e ${dir}/lazy.json && test -f ${dir}/disk`);
          } else {
            const disk = JSON.parse(await sh(`cat ${dir}/lazy.json`));
            object = `fleet/${disk.key}`;
            assert.equal(store.held.get(object)?.length, 8 * 1024 * 1024);
            await sh(`test ! -e ${dir}/disk`);
          }
          const resumed = await api("POST", `${at}/resume`, user, { timeout: 120 });
          assert.equal(resumed.status, 201, resumed.text);
          if (mode === "lazy") {
            assert.ok(!store.seen.some((line) => line.startsWith(`RANGE ${object} `)));
            const result = await sh(
              `qemu-io -f raw -c 'read -P 0x41 0 4k' 'nbd+unix:///?socket=${dir}/nbd' 2>&1`,
            );
            assert.doesNotMatch(result, /failed|rror/, result);
            assert.ok(store.seen.includes(`RANGE ${object} 0-4194303`));
            assert.ok(store.held.has(object));
          } else {
            await sh(`test ! -e ${dir}/lazy.json && test ! -e ${dir}/nbd`);
            assert.equal(await sh(`head -c 4 ${dir}/disk`), "AAAA");
            if (mode === "eager") assert.ok(!store.held.has(object));
          }
        } finally {
          await box.kill();
        }
      } finally {
        store.close();
        await restart("");
      }
    }
  },
);

await step(
  "a disk-only timeout offloads the disk and deleting the sandbox removes it",
  async () => {
    const store = await objectStore();
    let id;
    try {
      await restart(store.env, "--lazy-resume true");
      const made = await api("POST", "/sandboxes", user, {
        templateID: "firmware",
        timeout: 4,
        autoPause: true,
        autoPauseMemory: false,
      });
      assert.equal(made.status, 201, made.text);
      id = made.json.sandboxID;
      const dir = `${process.env.MICROVM_HOME}/machines/${id}`;
      const sh = async (line) => (await promisify(execFile)("sudo", ["sh", "-c", line])).stdout;
      await sh(`printf saved > ${dir}/disk && truncate -s 4M ${dir}/disk`);
      let marker = "";
      for (let i = 0; i < 80 && !marker; i++) {
        await pause(200);
        marker = await sh(`test ! -e ${dir}/disk && cat ${dir}/lazy.json || true`);
      }
      assert.ok(marker, "the timeout did not offload the paused disk");
      const object = `fleet/${JSON.parse(marker).key}`;
      assert.equal(store.held.get(object)?.subarray(0, 5).toString(), "saved");
      assert.equal((await api("GET", `/sandboxes/${id}`, user)).json.state, "paused");
      assert.equal((await api("DELETE", `/sandboxes/${id}`, user)).status, 204);
      id = undefined;
      assert.ok(!store.held.has(object), "the deleted sandbox left its disk in the store");
    } finally {
      if (id) await api("DELETE", `/sandboxes/${id}`, user).catch(() => {});
      store.close();
      await restart("");
    }
  },
);

await step(
  "v3 disk images serve checked zstd frames by range and reject corrupt data",
  async () => {
    const store = await objectStore();
    let box;
    try {
      await restart(
        `${store.env} MICROVM_DISK_COMPRESSION=zstd MICROVM_LAZY_FILL=0`,
        "--lazy-resume true",
      );
      box = await Sandbox.create("firmware", { timeoutMs: 120_000 });
      const at = `/sandboxes/${box.sandboxId}`;
      const dir = `${process.env.MICROVM_HOME}/machines/${box.sandboxId}`;
      const sh = async (line) => (await promisify(execFile)("sudo", ["sh", "-c", line])).stdout;
      const mib = 1024 * 1024;
      const expected = Buffer.alloc(2 * mib + 512);
      expected.fill(0x41, 0, 4096);
      expected.fill(0x5a, 2 * mib);
      execFileSync("sudo", ["tee", `${dir}/disk`], {
        input: expected,
        stdio: ["pipe", "ignore", "pipe"],
      });
      const paused = await api("POST", `${at}/pause`, user, { memory: false });
      assert.equal(paused.status, 204, paused.text);
      const key = `fleet/${JSON.parse(await sh(`cat ${dir}/lazy.json`)).key}`;
      assert.ok(key.endsWith("/rootfs.blk"));
      const image = store.held.get(key);
      const index = JSON.parse(store.held.get(`${key}.json`));
      assert.equal(index.version, 3);
      assert.equal(index.block_size, mib);
      assert.equal(index.original_size, expected.length);
      assert.equal(index.uncompressed_size, expected.length);
      assert.equal(index.compressed_size, image.length);
      assert.equal(index.blocks.length, 3);
      let next = 0;
      for (const [i, [offset, length]] of index.blocks.entries()) {
        assert.equal(offset, next);
        next += length;
        const raw = execFileSync("zstd", ["-dqc"], {
          input: image.subarray(offset, next),
          maxBuffer: 2 * mib,
        });
        assert.ok(raw.equals(expected.subarray(i * mib, (i + 1) * mib)), `frame ${i}`);
      }
      assert.equal(next, image.length);
      const resumed = await api("POST", `${at}/resume`, user, { timeout: 120 });
      assert.equal(resumed.status, 201, resumed.text);
      const io = (cmd) => sh(`qemu-io -f raw -c '${cmd}' 'nbd+unix:///?socket=${dir}/nbd' 2>&1`);
      assert.doesNotMatch(await io("read -P 0x5a 2M 512"), /failed|rror/);
      const [offset, length] = index.blocks[2];
      assert.deepEqual(
        store.seen.filter((line) => line.startsWith(`RANGE ${key} `)),
        [`RANGE ${key} ${offset}-${offset + length - 1}`],
      );
      const damaged = Buffer.from(image);
      damaged[index.blocks[0][1] - 1] ^= 1;
      store.held.set(key, damaged);
      const failed = await io("read 0 4k").catch((error) => error.stdout);
      assert.match(failed, /read failed|Input\/output error/);
      store.held.set(key, image);
      assert.doesNotMatch(await io("read -P 0x41 0 4k"), /failed|rror/);
      assert.doesNotMatch(await io("read -P 0 1M 4k"), /failed|rror/);
      for (let i = 0; i < 60 && store.held.has(`${key}.json`); i++) await pause(100);
      assert.ok(!store.held.has(key) && !store.held.has(`${key}.json`));
    } finally {
      if (box) await box.kill();
      store.close();
      await restart("");
    }
  },
  60_000,
);

await step(
  "a disk in the store is served as it is read, and writes stay here",
  async () => {
    const store = await objectStore();
    const home = process.env.MICROVM_HOME;
    const more = [`MV_GUEST=${process.env.MV_GUEST}`, "MICROVM_KERNEL=/bin/true"];
    const sh = async (line) => (await promisify(execFile)("sudo", ["sh", "-c", line])).stdout;
    const run = (...args) =>
      sh([`env MICROVM_HOME=${home}`, store.env, ...more, ...args].join(" "));
    const program = process.env.MICROVM_BIN;
    const box = await Sandbox.create("firmware", { timeoutMs: 120_000 });
    const id = box.sandboxId;
    const dir = `${home}/machines/${id}`;
    const object = `fleet/paused/${id}.disk`;
    // 20 MiB, five parts of 4 MiB, of which the second and fourth are zero.
    await sh(`truncate -s 20M ${dir}/disk`);
    for (const [letter, block] of [
      ["A", 0],
      ["B", 2304],
      ["C", 4352],
    ]) {
      await sh(
        `head -c 4096 /dev/zero | tr '\\0' ${letter} | dd of=${dir}/disk bs=4096 seek=${block} conv=notrunc status=none`,
      );
    }
    const contents = (path) => execFileSync("sudo", ["cat", path], { maxBuffer: 64 * 1024 * 1024 });
    const expected = contents(`${dir}/disk`);
    await run(program, "pause", id, "--to-store");
    assert.equal(store.held.get(object).length, 3 * 4 * 1024 * 1024);
    await run(
      "MICROVM_LAZY_FILL=0 MICROVM_LAZY_RESUME=true",
      program,
      "resume",
      id,
      "--from-store",
    );
    const nbd = `'nbd+unix:///?socket=${dir}/nbd'`;
    const io = async (...commands) => {
      const said = await sh(
        `qemu-io -f raw ${commands.map((c) => `-c '${c}'`).join(" ")} ${nbd} 2>&1`,
      );
      assert.doesNotMatch(said, /failed|rror/, said);
    };
    const here = async () => [...Buffer.from(await sh(`base64 ${dir}/lazy.have`), "base64")];
    assert.deepEqual(await here(), [0, 1, 0, 1, 0]);
    await io("read -P 0x42 9M 4k");
    assert.deepEqual(await here(), [0, 1, 1, 1, 0]);
    assert.ok(store.seen.includes(`RANGE ${object} 4194304-8388607`), "read in ranges");
    const kept = Buffer.from(store.held.get(object));
    // A part that is written over in part is fetched first.
    await io("write -P 0x5a 1000 100", "flush");
    await io("read -P 0x41 0 1000", "read -P 0x5a 1000 100", "read -P 0x41 1100 2996");
    assert.deepEqual(await here(), [1, 1, 1, 1, 0]);
    assert.ok(kept.equals(store.held.get(object)), "a write went to the store");
    await assert.rejects(run(program, "snapshot", id, "part"), /still in the store/);
    await assert.rejects(run(program, "pause", id, "--to-store"), /still in the store/);
    expected.fill(0x5a, 1000, 1100);
    await sh(`qemu-img convert -f raw -O raw ${nbd} ${dir}/../../read-back`);
    assert.ok(contents(`${home}/read-back`).equals(expected), "not the disk that was put away");
    const gone = async () => {
      for (let i = 0; i < 100 && (await sh(`ls ${dir}`)).includes("lazy."); i++) await pause(100);
      assert.doesNotMatch(await sh(`ls ${dir}`), /lazy\./);
      for (let i = 0; i < 100 && store.held.has(object); i++) await pause(100);
      assert.ok(!store.held.has(object), "the store's copy stays");
    };
    await gone();
    // Left alone, it brings the whole disk by itself.
    await run(program, "pause", id, "--to-store");
    await run(program, "resume", id, "--from-store", "--lazy");
    await gone();
    assert.ok(contents(`${dir}/disk`).equals(expected));
    // A cold re-export combines local writes with the still unread parts.
    await run(program, "pause", id, "--to-store");
    await run("MICROVM_LAZY_FILL=0", program, "resume", id, "--from-store", "--lazy");
    await io("write -P 0x5b 8192 4k", "flush");
    expected.fill(0x5b, 8192, 8192 + 4096);
    assert.deepEqual(await here(), [1, 1, 0, 1, 0]);
    await run(program, "pause", id, "--disk-only");
    await run(program, "pause", id, "--to-store");
    await run(program, "resume", id, "--from-store");
    assert.ok(contents(`${dir}/disk`).equals(expected), "re-export lost a local or remote block");
    assert.ok(!store.held.has(object));
    // Thrown away before it is all here: the store's copy goes too.
    await run(program, "pause", id, "--to-store");
    await run("MICROVM_LAZY_FILL=0", program, "resume", id, "--from-store", "--lazy");
    assert.ok(store.held.has(object));
    await run(program, "stop", id);
    assert.ok(!store.held.has(object), "the store's copy stays");
    store.close();
  },
  90_000,
);
await step(
  "metrics are kept while nobody looks, and after a pause",
  async () => {
    const from = await Sandbox.create("base", { timeoutMs: 120_000 });
    await pause(12_000);
    const path = `/sandboxes/${from.sandboxId}/metrics`;
    // Nobody has asked until now; the last line is what it uses at this moment.
    const kept = (await api("GET", path)).json;
    assert.ok(kept.length >= 3, JSON.stringify(kept));
    const [first, second] = kept;
    assert.ok(second.timestampUnix - first.timestampUnix >= 4, JSON.stringify(kept));
    assert.ok(first.memTotal > 0 && first.memUsed > 0);
    const only = await api("GET", `${path}?end=${first.timestampUnix}`);
    assert.deepEqual(only.json, [first]);
    await from.pause();
    assert.ok((await api("GET", path)).json.length >= kept.length - 1);
    assert.equal((await from.getInfo()).state, "paused");
    assert.match(cli("metrics", from.sandboxId, "--history"), /% busy, memory /);
    await from.kill();
  },
  60_000,
);
await step("the server starts anew and finds its sandboxes", async () => {
  await box.files.write("/tmp/kept", "still here");
  execSync("sudo pkill -f '[m]icrovm serve'");
  await pause(500);
  execSync(
    `sudo env MICROVM_HOME=${process.env.MICROVM_HOME} MV_GUEST=${process.env.MV_GUEST} MICROVM_KERNEL=/bin/true MV_CPUS=/tmp/cpus MV_INIT=/tmp/fake-init MICROVM_PORT=${new URL(url).port} MICROVM_DOMAIN=vm.test MICROVM_ADMIN_TOKEN=given-for-this-test-only ${process.env.MICROVM_BIN} serve >>/tmp/serve.log 2>&1 &`,
  );
  for (let i = 0; i < 50; i++) {
    if (await fetch(`${url}/health`).catch(() => null)) break;
    await pause(100);
  }
  assert.equal(await box.files.read("/tmp/kept"), "still here");
  const again = await Sandbox.connect(box.sandboxId);
  assert.equal((await again.commands.run("echo yes")).stdout, "yes\n");
  // Its settings came from the environment.
  assert.equal((await api("GET", `/sandboxes/${box.sandboxId}`)).json.domain, "vm.test");
  const other = { "X-Admin-Token": "given-for-this-test-only" };
  assert.equal((await api("GET", "/nodes", other)).status, 200);
  assert.equal((await api("GET", "/nodes", admin)).status, 401);
});
await box.kill();

await step("template endpoints answer as vibemon's do", async () => {
  const no = async (status, message, method, path, body, who = user) => {
    const r = await api(method, path, who, body);
    assert.deepEqual([r.status, r.json.message], [status, message], `${method} ${path}`);
  };
  const v3 = "/v3/templates";
  await no(400, "Name is required", "POST", v3, {});
  await no(400, "Name must be at most 128 characters", "POST", v3, { name: "a".repeat(129) });
  const elsewhere = "Namespace 'nobody' does not match the team namespace 'local'";
  await no(400, elsewhere, "POST", v3, { name: "nobody/shape" });
  const barred = "You are not allowed to access this team";
  await no(403, barred, "POST", v3, { name: "shape", teamID: "nobody" });
  await no(403, barred, "GET", "/templates?teamID=nobody");
  const made = await api("POST", v3, user, { name: "shape:v2", tags: ["V3"] });
  assert.equal(made.status, 202);
  const { buildID, templateID: id, ...rest } = made.json;
  assert.match(id, /^[a-z0-9]{20}$/);
  assert.match(buildID, /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-a[0-9a-f]{3}-[0-9a-f]{12}$/);
  assert.deepEqual(rest, {
    public: false,
    names: ["local/shape"],
    tags: ["v2", "v3"],
    aliases: ["shape"],
  });
  const plain = await api("POST", v3, user, { name: "local/shape" });
  assert.deepEqual(plain.json.tags, ["default"]);
  const at = `/templates/shape/builds/${buildID}`;
  const start = `/v2${at}`;
  const neither = "must specify either fromImage or fromTemplate";
  await no(400, neither, "POST", start, {});
  const both = "cannot specify both fromImage and fromTemplate";
  await no(400, both, "POST", start, { fromImage: "base", fromTemplate: "base" });
  await no(400, "Invalid build ID", "POST", "/v2/templates/shape/builds/gone", {
    fromImage: "base",
  });
  const absent = "00000000-0000-4000-a000-000000000000";
  await no(404, `build '${absent}' not found`, "POST", `/v2/templates/${id}/builds/${absent}`, {
    fromImage: "base",
  });
  const hash = "0".repeat(64);
  for (const [steps, message] of [
    [[{ type: "HEALTHCHECK" }], "command type HEALTHCHECK is not implemented"],
    [[{ type: "env", args: ["K"] }], "invalid step 1 (env): expected key/value pairs"],
    [[{ type: "RUN" }], "invalid step 1 (RUN): expected [command, user?]"],
    [[{ type: "COPY", args: ["a", "/b"] }], "invalid step 1 (COPY): filesHash is required"],
    [
      [{ type: "COPY", args: ["a", "/b", "", "999"], filesHash: hash }],
      "invalid step 1 (COPY): invalid mode '999'",
    ],
    [
      [{ type: "ADD", args: ["a", "/b"], filesHash: hash }],
      `files for step 1 (${hash}) were not uploaded`,
    ],
  ]) {
    await no(400, message, "POST", start, { fromImage: "base", steps });
  }
  await no(400, "template 'none-such' not found", "POST", start, { fromTemplate: "none-such" });
  // One that waits has no lines.
  const waiting = await api("GET", `${at}/status`);
  assert.deepEqual(waiting.json, {
    logs: [],
    logEntries: [],
    templateID: id,
    buildID,
    status: "waiting",
  });
  for (const [query, message] of [
    ["status?logsOffset=-1", "logsOffset must not be negative"],
    ["status?limit=101", "limit must be between 0 and 100"],
    ["status?level=loud", "invalid log level 'loud'"],
    ["logs?cursor=-1", "cursor must not be negative"],
    ["logs?direction=up", "invalid direction 'up'"],
    ["logs?source=old", "invalid source 'old'"],
  ]) {
    await no(400, message, "GET", `${at}/${query}`);
  }
  await no(400, "Invalid files hash", "GET", "/templates/shape/files/abc");
  await no(404, "template 'none-such' not found", "GET", `/templates/none-such/files/${hash}`);
  // The list, whole and in parts.
  const all = (await api("GET", "/templates")).json;
  const one = all.find((t) => t.templateID === id);
  assert.equal((await api("GET", `/templates/${id}`)).json.templateID, id);
  assert.match(one.createdAt, /T\d\d:\d\d:\d\d\.\d{3}Z$/);
  assert.deepEqual([one.names, one.aliases, one.createdBy], [["local/shape"], ["shape"], null]);
  assert.deepEqual([one.lastSpawnedAt, one.buildStatus, one.buildCount], [null, "waiting", 2]);
  assert.ok(!("builds" in one));
  const first = await api("GET", "/v2/templates?limit=1");
  assert.equal(first.json.length, 1);
  const token = first.headers.get("x-next-token");
  const second = await api("GET", `/v2/templates?limit=1&nextToken=${token}`);
  assert.notEqual(second.json[0].templateID, first.json[0].templateID);
  await no(400, "limit must be between 1 and 100", "GET", "/v2/templates?limit=0");
  await no(400, "Invalid next token", "GET", "/v2/templates?nextToken=%25");
  const detail = await api("GET", "/templates/shape?limit=1");
  assert.equal(detail.json.builds.length, 1);
  assert.ok(detail.headers.get("x-next-token"));
  assert.ok("diskSizeMB" in detail.json.builds[0] && !("finishedAt" in detail.json.builds[0]));
  const v1 = await api("PATCH", "/templates/shape", user, { public: true });
  assert.deepEqual([v1.status, v1.text], [200, ""]);
  const v2 = await api("PATCH", "/v2/templates/shape", user, { public: false });
  assert.deepEqual(v2.json, { names: ["local/shape"] });
  assert.equal((await api("DELETE", "/templates/shape")).status, 204);
});
await step("machines and templates of before are still found", async () => {
  const home = process.env.MICROVM_HOME;
  // A template that was saved without an ID has the one that its name gives.
  const id = createHash("sha256").update("template oldone").digest("hex").slice(0, 20);
  execSync(`echo '{"createdAt":"2026-01-01T00:00:00Z"}' | sudo tee ${home}/templates/oldone.json`);
  const all = (await api("GET", "/templates")).json;
  assert.equal(all.find((t) => t.aliases[0] === "oldone").templateID, id);
  assert.equal((await api("GET", `/templates/${id}`)).json.templateID, id);
  // By its ID, the known template is as good as by its name.
  const base = createHash("sha256").update("template base").digest("hex").slice(0, 20);
  const made = await api("POST", "/sandboxes", user, { templateID: base, timeout: 60 });
  assert.equal(made.status, 201, made.text);
  assert.match(made.json.sandboxID, /^i[a-z0-9]{20}$/);
  assert.deepEqual([made.json.templateID, made.json.alias], [base, "base"]);
  const shown = async (name) => (await api("GET", `/sandboxes/${name}`)).json;
  const one = await shown(made.json.sandboxID);
  assert.match(one.startedAt, /T\d\d:\d\d:\d\d\.\d{3}Z$/);
  assert.equal((await api("GET", `/sandboxes/${made.json.sandboxID}-abc123`)).status, 404);
  assert.equal((await api("GET", `/sandboxes/${made.json.sandboxID}-6532622b`)).status, 200);
  const upper = await api("GET", "/sandboxes/Nope");
  assert.deepEqual([upper.status, upper.json.message], [400, "Invalid sandbox ID"]);
  // What was kept of it before milliseconds were: the second is all there is.
  execSync(
    `sudo sed -i 's/"started_ms":[0-9]*,//' ${home}/machines/${made.json.sandboxID}/life.json`,
  );
  assert.match((await shown(made.json.sandboxID)).startedAt, /\.000Z$/);
  await api("DELETE", `/sandboxes/${made.json.sandboxID}`);
  // A machine under a name of before is found under it.
  execSync(
    `sudo env MICROVM_HOME=${home} MV_GUEST=${process.env.MV_GUEST} MICROVM_KERNEL=/bin/true ${process.env.MICROVM_BIN} start sbx-0123456789abcdef --image base`,
  );
  assert.equal((await shown("sbx-0123456789abcdef")).sandboxID, "sbx-0123456789abcdef");
  cli("stop", "sbx-0123456789abcdef");
  await api("DELETE", "/templates/oldone");
});
await step("a volume's files, as vibemon keeps them", async () => {
  const files = (await api("POST", "/volumes", user, { name: "files" })).json.volumeID;
  const taken = await api("POST", "/volumes", user, { name: "files" });
  const exists = "Volume with name 'files' already exists";
  assert.deepEqual([taken.status, taken.json.message], [409, exists]);
  const gone = await api("GET", "/volumes/gone", user);
  assert.deepEqual([gone.status, gone.json.message], [404, "Volume 'gone' not found"]);
  const { token } = (await api("GET", `/volumes/${files}`, user)).json;
  const call = async (method, op, query, body) => {
    const r = await fetch(`${url}/volumecontent/${files}/${op}?${query}`, {
      method,
      body,
      headers: { Authorization: `Bearer ${token}` },
    });
    const text = await r.text();
    return [r.status, text.startsWith("{") || text.startsWith("[") ? JSON.parse(text) : text];
  };
  const refused = async (method, op, query, status, code, message, body) =>
    assert.deepEqual(await call(method, op, query, body), [status, { code, message }]);
  // The folders above a file are made, and a file that is there stays.
  assert.equal((await call("PUT", "file", "path=/a/b.txt", "one"))[0], 201);
  const there = "path /a/b.txt already exists";
  await refused("PUT", "file", "path=/a/b.txt", 409, "conflict", there, "two");
  assert.equal((await call("PUT", "file", "path=/a/b.txt&force=true&mode=384", "two"))[0], 201);
  assert.deepEqual(await call("GET", "file", "path=a/b.txt"), [200, "two"]);
  assert.equal((await call("GET", "path", "path=/a/b.txt"))[1].mode, 384);
  const [, timed] = await call("GET", "path", "path=/a/b.txt");
  for (const k of ["atime", "mtime", "ctime"]) assert.match(timed[k], /T\d\d:\d\d:\d\d\.\d{9}Z$/);
  const owned = await call("PATCH", "path", "path=/a/b.txt", '{"uid":1234,"gid":1235}');
  assert.deepEqual([owned[1].uid, owned[1].gid], [1234, 1235]);
  await refused("GET", "file", "path=/none", 404, "not_found", "path /none not found");
  await refused("GET", "file", "path=/a", 400, "invalid", "/a is not a file");
  await refused("GET", "dir", "path=/a/b.txt", 400, "invalid", "/a/b.txt is not a directory");
  await refused("GET", "dir", "", 400, "invalid", "missing path");
  await refused("GET", "what", "path=/", 404, "not_found", "unknown operation 'what'");
  await refused("POST", "file", "path=/x", 405, "invalid", "POST file is not supported");
  await refused("DELETE", "path", "path=/", 400, "invalid", "cannot delete the volume root");
  assert.equal((await call("DELETE", "path", "path=/a"))[0], 204);
  await refused("GET", "path", "path=/a", 404, "not_found", "path /a not found");
  assert.equal((await api("DELETE", `/volumes/${files}`, user)).status, 204);
});
await step("secrets, keys, events and webhooks, as vibemon answers them", async () => {
  const no = async (status, message, method, path, body, who = user) => {
    const r = await api(method, path, who, body);
    assert.deepEqual([r.status, r.json.message], [status, message], `${method} ${path}`);
  };
  for (const name of ["first-one", "second-one"]) {
    await api("POST", "/secrets", user, { name, value: "v" });
    // Listed by the millisecond they were made in, newest first.
    await new Promise((go) => setTimeout(go, 5));
  }
  const page = await api("GET", "/secrets?limit=1");
  assert.equal(page.json[0].name, "second-one", JSON.stringify(page.json));
  const rest = await api("GET", `/secrets?nextToken=${page.headers.get("x-next-token")}`);
  assert.equal(rest.json[0].name, "first-one");
  await no(400, "limit must be between 1 and 100", "GET", "/secrets?limit=101");
  const missing = "authorization header is missing";
  await no(
    401,
    missing,
    "POST",
    "/api-keys",
    { name: "by-admin" },
    {
      "X-Admin-Token": "given-for-this-test-only",
      "X-Team-ID": "local",
    },
  );
  await no(400, "offset must be a non-negative integer", "GET", "/events/sandboxes?offset=-1");
  const killed = "sandbox.lifecycle.killed";
  const some = await api("GET", `/events/sandboxes?types[]=${killed}&limit=3`);
  assert.ok(some.json.length > 0 && some.json.every((e) => e.type === killed), some.text);
  const hook = { name: "h", events: [killed], signatureSecret: "s" };
  const at = "/events/webhooks";
  await no(400, "url must be an absolute URL", "POST", at, { ...hook, url: "nowhere" });
  await no(400, "url must be an http or https URL", "POST", at, { ...hook, url: "ftp://a/b" });
});
await step("signing in, access tokens and nodes, in vibemon's words", async () => {
  const gone = await api("POST", "/access-tokens", {}, { name: "old" });
  assert.equal(gone.status, 410);
  assert.match(gone.json.message, /^E2B_ACCESS_TOKEN is deprecated/);
  const page = await fetch(`${url}/docs/api/cli?next=https%3A%2F%2Felsewhere`);
  assert.equal(page.status, 400);
  assert.match(await page.text(), /Start the sign-in from the CLI with <code>e2b auth login/);
  const own = { "X-Admin-Token": "given-for-this-test-only" };
  const [node] = (await api("GET", "/nodes", own)).json;
  assert.equal(node.id, "local");
  assert.ok(node.metrics.memoryTotalBytes > 0 && node.metrics.cpuCount > 0);
  assert.ok(node.maxSandboxes > 0 && node.machineInfo.cpuArchitecture);
  const no = async (status, message, path, body) => {
    const r = await api("POST", path, own, body);
    assert.deepEqual([r.status, r.json.message], [status, message], path);
  };
  await no(404, "node 'n9' not found", "/nodes/n9", { status: "ready" });
  await no(400, "status is required", "/nodes/local", {});
  const standby = "node status 'standby' cannot be set by an operator";
  await no(400, standby, "/nodes/local", { status: "standby" });
  await no(400, "invalid node status 'resting'", "/nodes/local", { status: "resting" });
});
await step("the operator's teams, and one deleted, as vibemon tells them", async () => {
  const own = { "X-Admin-Token": "given-for-this-test-only" };
  const id = cli("team", "create", "passing");
  cli("team", "key", id, "one");
  const all = (await api("GET", "/admin/teams", own)).json;
  assert.deepEqual(
    all.map((t) => t.name),
    all.map((t) => t.name).toSorted(),
  );
  const mine = all.find((t) => t.teamID === id);
  assert.deepEqual([mine.slug, mine.blocked, mine.system], ["passing", false, false]);
  assert.deepEqual(mine.sandboxes, { running: 0, paused: 0 });
  assert.equal(mine.limits.maxConcurrentBuilds, 20);
  const gone = await api("DELETE", `/admin/teams/${id}`, own);
  assert.equal(gone.status, 200, gone.text);
  assert.deepEqual([gone.json.teamID, gone.json.slug, gone.json.apiKeys], [id, "passing", 1]);
  const again = await api("DELETE", `/admin/teams/${id}`, own);
  assert.deepEqual([again.status, again.json.message], [404, `team '${id}' not found`]);
});
await step("a setting of vibemon's that means nothing here is refused with why", async () => {
  const refused = (setting) => {
    const ran = spawnSync(
      "sudo",
      [
        "env",
        `MICROVM_HOME=${process.env.MICROVM_HOME}`,
        setting,
        process.env.MICROVM_BIN,
        "serve",
      ],
      { encoding: "utf8", timeout: 5000 },
    );
    assert.equal(ran.status, 125, `${setting}: ${ran.status} ${ran.stderr}`);
    return ran.stderr;
  };
  if (process.platform === "linux") {
    // Linux takes TAP, a pool, a VMM user, a GPU driver and huge pages.
    await restart(
      "MICROVM_NET=tap VMON_NET_POOL=172.20.0.0/16 MICROVM_VMM_USER=1000:1000 VMON_HUGEPAGE_POOL_MB=0",
    );
    await restart("VMON_GPU_DRIVER=/opt/gpu");
  } else {
    assert.match(refused("MICROVM_NET=tap"), /tap is a Linux host's network/);
    assert.match(refused("VMON_NET_POOL=172.20.0.0/16"), /NET_POOL .*macOS gives/);
    assert.match(refused("VMON_GPU_DRIVER=/opt/gpu"), /cannot be given an NVIDIA GPU/);
    assert.match(refused("MICROVM_VMM_USER=1000:1000"), /only Linux's root/);
    assert.match(refused("VMON_HUGEPAGE_POOL_MB=64"), /no pool of huge pages/);
  }
  assert.match(refused("VMON_GOSSIP_LISTEN=0.0.0.0:7946"), /--cluster-listen/);
  // What they say where nothing is asked for is taken.
  await restart("VMON_NET=user VMON_HUGEPAGE_POOL_MB=0");
  await restart("");
});

await step("new machines start with the agent that the settings name", async () => {
  // A 64-bit ELF header with room for one program header, of the kind given.
  const elf = (kind) => {
    const b = Buffer.alloc(64 + 56 + 16);
    b.write("\x7fELF\x02\x01\x01", "latin1");
    b.writeUInt16LE(2, 16);
    b.writeUInt16LE(process.arch === "arm64" ? 183 : 62, 18);
    b.writeBigUInt64LE(64n, 32);
    b.writeUInt16LE(56, 54);
    b.writeUInt16LE(1, 56);
    b.writeUInt32LE(kind, 64);
    b.write("agent-of-my-own", 120);
    return b;
  };
  writeFileSync("/tmp/agent-static", elf(1));
  writeFileSync("/tmp/agent-loaded", elf(3));
  writeFileSync("/tmp/agent-text", "#!/bin/sh\n");
  for (const bad of ["/tmp/agent-loaded", "/tmp/agent-text", "/tmp/no-agent"]) {
    const ran = spawnSync(
      "sudo",
      [
        "env",
        `MICROVM_HOME=${process.env.MICROVM_HOME}`,
        `MICROVM_AGENT=${bad}`,
        process.env.MICROVM_BIN,
        "serve",
      ],
      { encoding: "utf8", timeout: 5000 },
    );
    assert.match(ran.stderr, /the agent .*(static Linux program|cannot be read)/, bad);
  }
  await restart("VMON_AGENT=/tmp/agent-static");
  const made = await Sandbox.create("base", { timeoutMs: 60_000 });
  execSync(
    `sudo grep -q agent-of-my-own ${process.env.MICROVM_HOME}/machines/${made.sandboxId}/initrd`,
  );
  await made.kill();
  await restart("");
});

await step("a machine's sockets are in the run folder when one is set", async () => {
  await restart("VMON_RUN_DIR=/tmp/mvrun");
  const made = await Sandbox.create("base", { timeoutMs: 60_000 });
  assert.equal((await made.commands.run("echo there")).stdout, "there\n");
  const sockets = () => execSync("sudo find /tmp/mvrun -type s", { encoding: "utf8" });
  assert.match(sockets(), /^\/tmp\/mvrun\/[0-9a-f]{16}\/(line|ctl)$/m);
  execSync(`sudo test ! -e ${process.env.MICROVM_HOME}/machines/${made.sandboxId}/line`);
  await made.kill();
  await pause(1000);
  assert.equal(sockets(), "");
  await restart("");
});

await step("a mount's endpoint inside the server's networks needs leave", async () => {
  const store = await objectStore();
  const ask = () =>
    api("POST", "/sandboxes", user, {
      templateID: "base",
      timeout: 30,
      vmonS3Mounts: [
        {
          path: "/mnt/own",
          uri: "s3://bucket/own-set",
          endpoint: store.at,
          credentials: { accessKeyId: "ASIAFAKE", secretAccessKey: "made-up-secret" },
        },
      ],
    });
  await restart(store.env);
  const kept_out = await ask();
  assert.equal(kept_out.status, 400, kept_out.text);
  assert.match(kept_out.json.message, /private or link-local/);
  await restart(`${store.env} VMON_S3_MOUNTS_ALLOW_PRIVATE=true`);
  const let_in = await ask();
  assert.equal(let_in.status, 201, let_in.text);
  await api("DELETE", `/sandboxes/${let_in.json.sandboxID}`);
  await restart("");
  store.close();
});
done();
