import assert from "node:assert/strict";
import { test } from "node:test";
import { spawn, execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createServer } from "node:http2";
import { once } from "node:events";
import { setTimeout as sleep } from "node:timers/promises";
import { webCall } from "./webcall.mjs";
import { notifications, deliver } from "./push.mjs";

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
