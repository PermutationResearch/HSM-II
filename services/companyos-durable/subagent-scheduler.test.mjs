import assert from "node:assert/strict";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { BACKGROUND_CONTEXT as ctx } from "@earendil-works/chord/context";
import { createModels } from "@earendil-works/pi-ai/models";
import { fauxProvider, fauxAssistantMessage } from "@earendil-works/pi-ai/providers/faux";
import { Harness, createRegistry } from "@earendil-works/pi-durable";
import { openNodeSqliteStorage } from "@earendil-works/pi-durable/storage/sqlite/node";
import { createScheduler, parseSchedule, nextCron } from "./subagent-scheduler.mjs";
import { createSubagentExtension } from "./subagents.mjs";

test("schedule parsing validates timestamps, duration and six-field UTC cron", () => {
  const now = Date.parse("2026-10-08T12:00:00Z");
  assert.equal(parseSchedule("+10m", now).nextAt, now + 600000);
  assert.equal(parseSchedule({ every: "5m" }, now).intervalMs, 300000);
  assert.equal(parseSchedule("5m", now).intervalMs, 300000);
  assert.equal(nextCron("*/15 * * * * *", now), now + 15000);
  assert.equal(nextCron("0 0 0 * * 0", now), Date.parse("2026-10-11T00:00:00Z"));
  assert.equal(nextCron("0 0 12 9 * 1", now), Date.parse("2026-10-09T12:00:00Z"));
  for (const schedule of ["bad", "2027-02-30T12:00:00Z", "2026-10-09T12:00:00", "+0s", { every: "Infinitys" }, { every: "1s", at: "+1s" }, "0 0 * * *", "60 * * * * *", "*/0 * * * * *", "0 0 0 31 2 *"]) assert.throws(() => parseSchedule(schedule, now));
});

async function fixture(t, spawn) {
  const directory = await mkdtemp(join(tmpdir(), "companyos-scheduler-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  let time = Date.parse("2026-10-08T12:00:00Z");
  const models = createModels(); const faux = fauxProvider(); models.setProvider(faux.provider);
  async function open() {
    const harness = await Harness.open(await openNodeSqliteStorage(join(directory, "state.sqlite")), { models, registry: createRegistry() }, ctx);
    const root = await harness.root(ctx, { agent: { model: { provider: faux.provider.id, modelId: faux.getModel().id } } });
    const scheduler = createScheduler({ harness, subagents: { spawn }, parentId: root.id, clock: () => time });
    return { root, scheduler, close: async () => { await scheduler.close(); await harness.close(ctx); } };
  }
  return { open, advance: milliseconds => { time += milliseconds; } };
}

test("pending admission persists across restart and replays the same spawn request", async t => {
  let attempts = 0; const requests = [];
  const { open, advance } = await fixture(t, async (_parent, args) => {
    requests.push(args.requestId);
    if (++attempts === 1) throw new Error("temporary capacity failure");
    return { id: "child-one" };
  });
  let runtime = await open();
  const args = { prompt: "durable job", schedule: "+1s", requestId: "create-one" };
  const job = await runtime.scheduler.create(runtime.root.id, args, ctx);
  await runtime.scheduler.tick(ctx); assert.equal(attempts, 0);
  advance(1000); await runtime.scheduler.tick(ctx);
  assert.equal((await runtime.scheduler.list(runtime.root.id, ctx))[0].error, "temporary capacity failure");
  await runtime.close(); runtime = await open();
  try {
    await runtime.scheduler.tick(ctx);
    const [finished] = await runtime.scheduler.list(runtime.root.id, ctx);
    assert.equal(finished.status, "completed"); assert.equal(finished.fires, 1);
    assert.equal(requests[0], requests[1]);
    assert.equal((await runtime.scheduler.create(runtime.root.id, args, ctx)).id, job.id);
    await runtime.scheduler.tick(ctx); assert.equal(attempts, 2);
  } finally { await runtime.close(); }
});

test("interval catchup coalesces missed fires, cancellation and owner checks hold", async t => {
  const seen = [];
  const { open, advance } = await fixture(t, async (_parent, args) => { seen.push(args); return { id: "child-one" }; });
  const runtime = await open();
  try {
    const job = await runtime.scheduler.create(runtime.root.id, { prompt: "check", name: "monitor", schedule: { every: "1s" } }, ctx);
    advance(10000); await Promise.all([runtime.scheduler.tick(ctx), runtime.scheduler.tick(ctx)]);
    assert.equal(seen.length, 1);
    advance(1000); await runtime.scheduler.tick(ctx); assert.equal(seen.length, 2);
    assert.equal(seen[1].resume, undefined); assert.notEqual(seen[0].name, seen[1].name);
    assert.match(seen[1].name, /^monitor@/);
    assert.notEqual(seen[0].requestId, seen[1].requestId);
    await runtime.scheduler.cancel(runtime.root.id, job.id, ctx);
    advance(1000); await runtime.scheduler.tick(ctx); assert.equal(seen.length, 2);
    await assert.rejects(runtime.scheduler.list("other", ctx), /root conversation/);
    await assert.rejects(runtime.scheduler.cancel(runtime.root.id, "unknown", ctx), /Unknown schedule/);
    await assert.rejects(runtime.scheduler.create(runtime.root.id, { prompt: "x", schedule: "+1s", resume: "reader" }, ctx), /cannot resume/);
    await assert.rejects(runtime.scheduler.create(runtime.root.id, { prompt: "x", schedule: "+1s", run_in_background: false }, ctx), /background/);
  } finally { await runtime.close(); }
});

test("close joins admitted tick work and never starts timers implicitly", async t => {
  let release; const gate = new Promise(resolve => { release = resolve; });
  let entered; const started = new Promise(resolve => { entered = resolve; });
  const { open, advance } = await fixture(t, async () => { entered(); await gate; return { id: "joined" }; });
  const runtime = await open();
  try {
    await runtime.scheduler.create(runtime.root.id, { prompt: "join", schedule: "+1s" }, ctx);
    advance(1000); const ticking = runtime.scheduler.tick(ctx); await started;
    let closed = false; const closing = runtime.scheduler.close().then(() => { closed = true; });
    await Promise.resolve(); assert.equal(closed, false);
    release(); await ticking; await closing;
    assert.equal((await runtime.scheduler.list(runtime.root.id, ctx))[0].status, "completed");
    assert.throws(() => runtime.scheduler.start(ctx), /closed/);
  } finally { release(); await runtime.close(); }
});

test("a crash after committed Agent admission does not create a second child on storage reopen", async t => {
  const directory = await mkdtemp(join(tmpdir(), "scheduler-admission-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const models = createModels(); const faux = fauxProvider(); models.setProvider(faux.provider);
  let time = Date.parse("2026-10-08T12:00:00Z"), crash = true, requests = 0;
  const open = async () => {
    const registry = createRegistry();
    const harness = await Harness.open(await openNodeSqliteStorage(join(directory, "state.sqlite")), { models, registry }, ctx);
    const root = await harness.root(ctx, { agent: { model: { provider: faux.provider.id, modelId: faux.getModel().id } } });
    const manager = createSubagentExtension({ harness }); registry.install(manager.extension);
    const scheduler = createScheduler({ harness, parentId: root.id, clock: () => time, subagents: {
      spawn: async (...args) => {
        const child = await manager.spawn(...args);
        await manager.result(root.id, child.id, ctx, { wait: true });
        if (crash) { crash = false; throw new Error("crash after committed admission"); }
        return child;
      },
    } });
    return { root, manager, scheduler, close: async () => { await scheduler.close(); await harness.close(ctx); } };
  };
  faux.setResponses([() => { requests++; return fauxAssistantMessage("once"); }]);
  let runtime = await open();
  await runtime.scheduler.create(runtime.root.id, { prompt: "once", notify: false, schedule: "+1s" }, ctx);
  time += 1000; await runtime.scheduler.tick(ctx); await runtime.close(); runtime = await open();
  try {
    await runtime.scheduler.tick(ctx);
    assert.equal((await runtime.manager.list(runtime.root.id, ctx)).length, 1, "same admitted request must reuse its child after restart");
    assert.equal(requests, 1, "scheduled prompt executes once after admission replay");
    assert.equal((await runtime.scheduler.list(runtime.root.id, ctx))[0].status, "completed");
  } finally { await runtime.close(); }
});

test("recurring named schedules create fresh conversations for each occurrence", async t => {
  const directory = await mkdtemp(join(tmpdir(), "scheduler-fresh-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const models = createModels(); const faux = fauxProvider(); models.setProvider(faux.provider);
  const registry = createRegistry();
  const harness = await Harness.open(await openNodeSqliteStorage(join(directory, "state.sqlite")), { models, registry }, ctx);
  const root = await harness.root(ctx, { agent: { model: { provider: faux.provider.id, modelId: faux.getModel().id } } });
  const manager = createSubagentExtension({ harness }); registry.install(manager.extension);
  let time = Date.parse("2026-10-08T12:00:00Z"); const seen = [];
  const scheduler = createScheduler({ harness, parentId: root.id, clock: () => time, subagents: {
    spawn: async (...args) => { seen.push(args[1]); const child = await manager.spawn(...args); await manager.result(root.id, child.id, ctx, { wait: true }); return child; },
  } });
  try {
    faux.setResponses([fauxAssistantMessage("first"), fauxAssistantMessage("second")]);
    await scheduler.create(root.id, { prompt: "poll", name: "monitor", notify: false, schedule: "1s" }, ctx);
    time += 1000; await scheduler.tick(ctx); time += 1000; await scheduler.tick(ctx);
    const children = await manager.list(root.id, ctx);
    assert.equal(children.length, 2, "each scheduled occurrence owns a fresh child conversation");
    assert.notEqual(children[0].conversationId, children[1].conversationId);
    assert.equal(seen.some(args => args.resume !== undefined), false, "scheduled agents never resume another occurrence");
    assert.notEqual(children[0].name, children[1].name);
    assert.equal((await scheduler.list(root.id, ctx))[0].agent.name, "monitor", "source schedule keeps its human name");
  } finally { await scheduler.close(); await harness.close(ctx); }
});

test("cancellation joins the claimed admission batch and prevents later fires", async t => {
  let release; const gate = new Promise(resolve => { release = resolve; });
  let enter; const started = new Promise(resolve => { enter = resolve; });
  let spawns = 0;
  const { open, advance } = await fixture(t, async () => { spawns++; enter(); await gate; return { id: "claimed" }; });
  const runtime = await open();
  try {
    const job = await runtime.scheduler.create(runtime.root.id, { prompt: "claimed", schedule: "1s" }, ctx);
    advance(1000); const tick = runtime.scheduler.tick(ctx); await started;
    let cancelled = false;
    const cancellation = runtime.scheduler.cancel(runtime.root.id, job.id, ctx).then(() => { cancelled = true; });
    await Promise.resolve(); assert.equal(cancelled, false, "cancellation joins already claimed admission");
    release(); await tick; await cancellation;
    advance(1000); await runtime.scheduler.tick(ctx);
    assert.equal(spawns, 1); assert.equal((await runtime.scheduler.list(runtime.root.id, ctx))[0].status, "cancelled");
  } finally { release(); await runtime.close(); }
});
