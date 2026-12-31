import { test } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { createServer } from "node:net";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { setTimeout as wait } from "node:timers/promises";

test(
  "grouped server acknowledges one claim and recovers committed values after SIGKILL",
  { timeout: 30000 },
  async (t) => {
    const exe = resolve(process.env.BLOOD_DURABLE || "./blood-durable");
    const work = await mkdtemp(join(tmpdir(), "grouped-"));
    const socket = createServer();
    socket.listen(0, "127.0.0.1");
    await once(socket, "listening");
    const port = String(socket.address().port);
    await new Promise((done) => socket.close(done));
    const endpoint = "http://127.0.0.1:" + port;
    const options = { cwd: work, env: { HOME: work, PATH: "/usr/bin:/bin" } };
    let child;
    const stop = async () => {
      if (child?.pid && child.exitCode === null && !child.signalCode) {
        const stopped = once(child, "exit");
        child.kill("SIGKILL");
        await stopped;
      }
    };
    t.after(async () => {
      await stop();
      await rm(work, { recursive: true });
    });
    async function request(path, method = "GET", data) {
      const res = await fetch(endpoint + path, {
        method,
        redirect: "error",
        signal: AbortSignal.timeout(3000),
        headers: { "Content-Type": "application/json" },
        body: data && JSON.stringify(data),
      });
      return { status: res.status, body: await res.json() };
    }
    async function start() {
      child = spawn(exe, [port, "fixture.db"], options);
      await once(child, "spawn");
      for (let i = 0; i < 100; i++) {
        assert.equal(child.exitCode, null);
        const ready = await request("/health").catch(() => null);
        if (ready?.body.ok) return;
        await wait(40);
      }
      assert.fail("Server failed to start");
    }
    await start();
    const path = "/v1/jobs/fixture";
    const job = { queue: "fixture", payload: "fixture-only" };
    assert.equal((await request(path, "PUT", job)).status, 201);
    const claims = await Promise.all(
      Array.from({ length: 16 }, () => request(path + "/claim", "POST")),
    );
    assert.equal(claims.filter((x) => x.status === 200).length, 1);
    assert.equal(claims.filter((x) => x.status === 409).length, 15);
    assert.equal((await request(path + "/complete", "POST")).body.state, "done");
    const feed = spawn(
      process.execPath,
      [fileURLToPath(new URL("session-counts.mjs", import.meta.url)), port],
      options,
    );
    const done = once(feed, "exit");
    let receipts = "";
    feed.stdout.on("data", (buf) => {
      receipts += buf;
    });
    const board = { sessions: [{ session: "private-name", pid: 42 }], units: [] };
    feed.stdin.end((JSON.stringify(board) + "\n").repeat(2));
    assert.equal((await done)[0], 0);
    const expected = JSON.stringify({ sessions: 1, units: 0 });
    assert.equal(receipts, expected + "\n");
    await stop();
    await start();
    assert.equal((await request(path)).body.state, "done");
    assert.equal((await request("/v1/values/session-counts")).body.value, expected);
  },
);
