import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { lab, opened, serve } from "./lab.mjs";

test("setup recognizes both GitHub delivery routes and rejects unrelated hooks", (t) => {
  const l = lab(t);
  for (const path of ["/webhook", "/webhook/github", "/webhook/other"]) {
    l.world({ api: { "repos/o/r/hooks": [{ config: { url: `https://me.example${path}` } }] } });
    const { stdout } = l.run("setup");
    assert.match(
      stdout,
      path === "/webhook/other" ? /^wrong +o\/r: news:/m : /^ok +o\/r: news$/m,
      path,
    );
  }
  assert.deepEqual(l.sent(), []);
});

test("readiness checks current settings while liveness stays available", async (t) => {
  const l = lab(t);
  const s = await serve(t, l);
  const probe = (path) => s.api(path, null, {});
  assert.deepEqual(await probe("/readyz"), { status: 200, body: { status: "ready" } });
  writeFileSync(join(l.root, "home/config.json"), "{");
  assert.deepEqual(await probe("/readyz"), { status: 503, body: { status: "unavailable" } });
  assert.deepEqual(await probe("/healthz"), { status: 200, body: { status: "ok" } });
});

test("signed delivery IDs survive a restart and replay only inactive work", async (t) => {
  const l = lab(t);
  l.config((c) => (c.parallel = 0));
  const path = "/webhook/github";
  const delivery = "github-123";
  const event = "o__r-triage-7";

  await t.test("admission requires a signature, event and delivery ID", async (t) => {
    const s = await serve(t, l);
    assert.equal((await s.hook("issues", opened(7), "wrong", { delivery, path })).status, 401);
    assert.equal((await s.hook("issues", opened(7), undefined, { path })).status, 400);
    assert.equal((await s.hook("", opened(7), undefined, { delivery, path })).status, 400);
    assert.deepEqual(l.events(), []);
    const accepted = await s.hook("issues", opened(7), undefined, { delivery, path });
    assert.equal(accepted.status, 202);
    assert.equal(accepted.delivery, delivery);
    assert.equal(accepted.state, "queued");
    assert.equal(accepted.event, event);
    assert.match(accepted.said, /^taken: /);
  });

  const s = await serve(t, l);
  const repeated = await s.hook("issues", opened(8), undefined, { delivery });
  assert.equal(repeated.status, 202);
  assert.equal(repeated.said, `known: ${event}`);
  const alias = await s.hook("issues", opened(7), undefined, { delivery: "again" });
  assert.equal(alias.said, `known: ${event}`);
  assert.deepEqual(
    l.events().map((e) => e.id),
    [event],
  );
  assert.equal(l.run("replay", delivery).status, 2);
  l.ok("stop", event);
  assert.equal(l.events()[0].state, "stopped");
  l.ok("replay", "again");
  assert.equal(l.events()[0].state, "waiting");
  assert.deepEqual(l.sent(), []);
});

test("duplicate deliveries never spend another slot or turn skipped requests into work", async (t) => {
  const l = lab(t);
  l.config((c) => {
    c.parallel = 0;
    c.strangers = 2;
  });
  const s = await serve(t, l);
  const send = (delivery, n) => s.hook("issues", opened(n), undefined, { delivery });
  const both = await Promise.all([send("one", 1), send("one", 2)]);
  assert.equal(both[0].event, both[1].event);
  assert.equal(both.filter((r) => r.said.startsWith("taken:")).length, 1);
  assert.equal((await send("two", 3)).state, "queued");
  assert.equal((await send("three", 4)).state, "skipped");
  assert.equal(l.run("replay", "three").status, 2);
  const ignored = await s.hook("unknown", opened(5), undefined, { delivery: "unused" });
  assert.equal(ignored.state, "skipped");
  assert.deepEqual(await send("unused", 6), ignored);
  assert.equal(l.run("replay", "unused").status, 2);
  assert.equal(l.run("replay", "missing").status, 2);
  assert.equal(l.events().length, 3);
  assert.deepEqual(l.sent(), []);
});
