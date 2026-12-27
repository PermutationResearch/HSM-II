import assert from "node:assert/strict";
import { test } from "node:test";
import { spawn, execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, statSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createServer } from "node:http2";
import { once } from "node:events";
import { setTimeout as sleep } from "node:timers/promises";
import { webCall, sealed, readAnswer } from "./webcall.mjs";
import { notifications, deliver, activityStart } from "./push.mjs";

test("defer pending waits while typing, discard resolved waits and honor notification settings", () => {
  const waiting = { name: "job", state: "blocked", prompt: "one", attached: true };
  const fresh = notifications(new Map(), [{ ...waiting, desktop_idle_ms: 1000 }], 5);
  assert.equal(fresh.messages.length, 0);
  const away = notifications(fresh.current, [{ ...waiting, desktop_idle_ms: 60000 }], 64);
  assert.equal(away.messages.length, 1);
  assert.equal(notifications(away.current, [waiting], 99).messages.length, 0);
  const done = [{ name: "job", state: "done" }];
  assert.equal(notifications(fresh.current, done, 10).messages.length, 0);
  assert.equal(notifications(fresh.current, done, 10, { finished: true }).messages.length, 1);
  const delay = notifications(new Map(), [waiting], 5);
  assert.equal(notifications(delay.current, [waiting], 34).messages.length, 0);
  assert.equal(notifications(delay.current, [waiting], 35).messages.length, 1);
  assert.equal(notifications(delay.current, [waiting], 15, { delay: 10 }).messages.length, 1);
  assert.equal(
    notifications(delay.current, [waiting], 55, { attention: false }).messages.length,
    0,
  );
  assert.equal(notifications(fresh.current, done, 184, {}, 5).live.aps.event, "update");
  assert.equal(notifications(fresh.current, done, 185, {}, 5).live.aps.event, "end");
  assert.equal(notifications(fresh.current, [waiting], 185, { live: false }).live.aps.event, "end");
});

test("remote starts respect recent input, focus delay, user choices and existing activities", () => {
  const session = { name: "job", state: "working", attached: true };
  const near = notifications(new Map(), [{ ...session, desktop_idle_ms: 500 }], 1);
  assert.equal(activityStart(near, false), null);
  const away = notifications(near.current, [{ ...session, desktop_idle_ms: 60000 }], 61);
  assert.equal(activityStart(away, false).aps.event, "start");
  assert.equal(activityStart(away, true), null);
  assert.equal(activityStart(notifications(new Map(), [], 1), false), null);
  const first = notifications(new Map(), [session], 1);
  assert.equal(activityStart(first, false), null);
  assert.equal(
    activityStart(notifications(first.current, [session], 31), false).aps.event,
    "start",
  );
  for (const setting of [{ live: false }, { attention: false, finished: false }]) {
    assert.equal(activityStart(notifications(first.current, [session], 60, setting), false), null);
  }
});

test("APNs alert and Live Activity payloads over a local HTTP/2 connection", async (t) => {
  const server = createServer();
  const received = [];
  server.on("stream", (stream, headers) => {
    let text = "";
    stream.on("data", (chunk) => (text += chunk));
    stream.on("end", () => {
      received.push([headers, JSON.parse(text)]);
      stream.respond({ ":status": 200 });
      stream.end();
    });
  });
  server.listen(0, "127.0.0.1");
  t.after(() => server.close());
  await once(server, "listening");
  const sessions = [{ name: "job", prompt: "one", state: "blocked", said: "private" }];
  const { current, messages, live } = notifications(new Map(), sessions, 60);
  assert.equal(notifications(current, sessions, 65).messages.length, 0);
  assert.equal(notifications(current, [{ ...sessions[0], prompt: "two" }], 66).messages.length, 1);
  const { connect } = await import("node:http2");
  for (const [platform, payload] of [
    ["ios", messages[0]],
    ["ios-live", live],
    ["ios-start", activityStart(notifications(new Map(), sessions, 60), false)],
  ]) {
    await deliver({ id: "phone", token: "abcd", platform }, payload, {}, "test", () =>
      connect("http://127.0.0.1:" + server.address().port),
    );
  }
  assert.equal(received[0][1].aps.category, "KEEP_PROMPT");
  assert.equal(received[0][1].prompt, "one");
  assert.equal(received[1][0]["apns-push-type"], "liveactivity");
  assert.deepEqual(received[1][1].aps["content-state"], {
    total: 1,
    blocked: 1,
    name: "job",
    prompt: "one",
  });
  assert.equal(received[2][0]["apns-push-type"], "liveactivity");
  assert.equal(received[2][0]["apns-priority"], "10");
  assert.equal(received[2][1].aps.event, "start");
  assert.equal(received[2][1].aps["attributes-type"], "KeepActivity");
  assert.deepEqual(received[2][1].aps.attributes, {});
  assert.deepEqual(received[2][1].aps["content-state"], received[1][1].aps["content-state"]);
  assert.ok(!JSON.stringify(received).includes("private"));
});

test(
  "sealed registration, stale prompt rejection, one approval and one denial",
  { timeout: 20000 },
  async (t) => {
    const bin = process.env.KEEP_BIN || "keep";
    const home = mkdtempSync(join(tmpdir(), "km-"));
    const env = { ...process.env, HSM_KEEP_DIR: home };
    const run = (...args) => execFileSync(bin, args, { env, timeout: 3000, encoding: "utf8" });
    const server = spawn(bin, ["serve", "--listen", "127.0.0.1:0"], { env });
    t.after(() => {
      server.kill();
      try {
        run("end", "job");
      } catch {}
      rmSync(home, { recursive: true, force: true });
    });
    const [line] = await once(server.stdout, "data");
    const { origin, hash } = new URL(line.toString().trim());
    const ask = (...args) => webCall(origin, Buffer.from(hash.slice(1), "hex"), ...args);
    assert.equal((await ask("mobile-register", "phone", "ios:abcd")).ok, true);
    assert.equal(statSync(join(home, "mobile.json")).mode & 0o777, 0o600);
    assert.ok(!run("mobile", "list").includes("abcd"));
    const register = (delay) =>
      ask(
        "mobile-register",
        "phone",
        JSON.stringify({
          platform: "ios",
          token: "abcd",
          settings: { delay, finished: true },
        }),
      );
    assert.equal((await register(20)).ok, true);
    assert.equal((await register(999)).ok, false);
    const [device] = JSON.parse(readFileSync(join(home, "mobile.json")));
    assert.equal(device.settings.delay, 20);
    assert.equal(device.settings.finished, true);
    assert.equal((await ask("mobile-register", "phone", "ios:-")).ok, true);
    assert.deepEqual(JSON.parse(run("mobile", "list")), []);
    run(
      "start",
      "job",
      "--",
      "/bin/sh",
      "-c",
      "for x in 1 2; do printf '\\033]7501;state=blocked\\007'; read choice; echo got-$choice; done; cat",
    );
    let last = "";
    for (const choice of ["allow", "deny"]) {
      let prompt;
      for (let i = 0; i < 50; i++) {
        prompt = JSON.parse((await ask("sessions")).text)[0]?.prompt;
        if (prompt && prompt !== last) break;
        await sleep(40);
      }
      assert.ok(prompt && prompt !== last);
      assert.equal((await ask("decide", "job", choice + ":old")).ok, false);
      assert.equal((await ask("decide", "job", choice + ":" + prompt)).ok, true);
      assert.equal((await ask("decide", "job", choice + ":" + prompt)).ok, false);
      last = prompt;
    }
    for (let i = 0; i < 50; i++) {
      if (/got-y.*got-n/s.test((await ask("screen", "job")).text)) return;
      await sleep(40);
    }
    assert.fail("missing terminal replies");
  },
);

test(
  "single-use invitation, independent credentials, persistence and revocation",
  { timeout: 15000 },
  async (t) => {
    const bin = process.env.KEEP_BIN || "keep";
    const home = mkdtempSync(join(tmpdir(), "kp-"));
    const env = { ...process.env, HSM_KEEP_DIR: home };
    const servers = [];
    t.after(() => {
      for (const server of servers) server.kill();
      rmSync(home, { recursive: true, force: true });
    });
    async function start(...flags) {
      const server = spawn(bin, ["serve", ...flags, "--listen", "127.0.0.1:0"], { env });
      servers.push(server);
      const [line] = await once(server.stdout, "data");
      return new URL(line.toString().trim());
    }
    const run = (...args) => execFileSync(bin, ["mobile", ...args], { env, encoding: "utf8" });
    const legacy = await start();
    const master = Buffer.from(legacy.hash.slice(1), "hex");
    async function redeem() {
      const { origin, hash } = await start("--pair");
      assert.ok(hash.startsWith("#pair-"));
      const invitation = Buffer.from(hash.slice(6), "hex");
      assert.ok(!invitation.equals(master));
      const pair = (body) => fetch(origin + "/pair", { method: "POST", body });
      assert.equal((await pair(sealed(invitation, "sessions"))).status, 401);
      await assert.rejects(webCall(origin, invitation, "sessions"), /401/);
      const body = sealed(invitation, "pair");
      const answer = await pair(body);
      assert.equal(answer.status, 200);
      const issued = readAnswer(invitation, body, await answer.text());
      assert.ok(issued.ok);
      const [key, id] = issued.text.split("~");
      assert.match(id, /^[0-9a-f]{16}$/);
      assert.equal(statSync(join(home, "device-" + id + ".key")).mode & 0o777, 0o600);
      assert.equal((await pair(body)).status, 401);
      assert.equal((await pair(sealed(invitation, "pair"))).status, 401);
      const secret = Buffer.from(key, "hex");
      assert.ok(!secret.equals(master) && !secret.equals(invitation));
      return { secret, id };
    }
    const a = await redeem(),
      b = await redeem();
    assert.ok(!a.secret.equals(b.secret));
    const sessions = async ({ id, secret }) => {
      const body = sealed(secret, "sessions");
      const r = await fetch(legacy.origin + "/call/" + id, { method: "POST", body });
      if (r.ok) assert.ok(readAnswer(secret, body, await r.text()).ok);
      return r.status;
    };
    assert.equal((await webCall(legacy.origin, master, "sessions")).ok, true);
    assert.equal(await sessions(a), 200);
    assert.equal(await sessions({ id: b.id, secret: a.secret }), 401);
    assert.deepEqual(run("devices").trim().split("\n").sort(), [a.id, b.id].sort());
    const register = async ({ id, secret }, suffix = "", platform = "ios") => {
      const body = sealed(secret, "mobile-register", id + suffix, platform + ":abcd");
      const response = await fetch(legacy.origin + "/call/" + id, { method: "POST", body });
      assert.ok(readAnswer(secret, body, await response.text()).ok);
    };
    await register(a);
    await register(a, "-start", "ios-start");
    await register(b);
    assert.equal(JSON.parse(run("list")).length, 3);
    run("revoke", a.id);
    assert.deepEqual(
      JSON.parse(run("list")).map((d) => d.id),
      [b.id],
    );
    assert.equal(await sessions(a), 401);
    assert.equal(await sessions(b), 200);
    assert.equal(run("devices").trim(), b.id);
  },
);
