import assert from "node:assert/strict";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { BACKGROUND_CONTEXT as ctx } from "@earendil-works/chord/context";
import { Type } from "@earendil-works/pi-ai";
import { createModels } from "@earendil-works/pi-ai/models";
import { fauxAssistantMessage, fauxProvider, fauxToolCall } from "@earendil-works/pi-ai/providers/faux";
import { createRegistry, Harness, defineExtension, defineTool } from "@earendil-works/pi-durable";
import { openNodeSqliteStorage } from "@earendil-works/pi-durable/storage/sqlite/node";
import { createSubagentExtension } from "./subagents.mjs";

async function fixture(t, maxConcurrent = 4, options = {}) {
  const directory = await mkdtemp(join(tmpdir(), "companyos-subagents-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const faux = fauxProvider();
  const models = createModels(); models.setProvider(faux.provider);
  const agent = { model: { provider: faux.provider.id, modelId: faux.getModel().id } };
  const open = async () => {
    const registry = createRegistry();
    const harness = await Harness.open(await openNodeSqliteStorage(join(directory, "state.sqlite")), { models, registry }, ctx);
    const root = await harness.root(ctx, { agent });
    const manager = createSubagentExtension({ harness, maxConcurrent, ...options }); registry.install(manager.extension);
    return { harness, root, manager, registry };
  };
  return { faux, open };
}

test("foreground child results, request replay, tool isolation and root ownership survive reopening", async t => {
  const { faux, open } = await fixture(t);
  let runtime = await open();
  try {
    const requests = [];
    faux.setResponses([request => { requests.push(request); return fauxAssistantMessage("child result"); }]);
    const args = { prompt: "Inspect this", name: "reader", requestId: "one", run_in_background: false };
    const child = await runtime.manager.spawn(runtime.root.id, args, ctx);
    assert.equal(child.status, "completed"); assert.equal(child.text, "child result");
    assert.equal((requests[0].tools ?? []).some(tool => tool.name === "Agent"), false);
    assert.deepEqual(await runtime.manager.spawn(runtime.root.id, args, ctx), child);
    await assert.rejects(runtime.manager.list(child.id, ctx), /root conversation/);
    await runtime.harness.close(ctx); runtime = await open();
    assert.deepEqual(await runtime.manager.result(runtime.root.id, child.id, ctx), child);
    assert.deepEqual(await runtime.manager.spawn(runtime.root.id, args, ctx), child);
    assert.equal(requests.length, 1);
    await assert.rejects(runtime.manager.spawn(runtime.root.id, { prompt: "x", isolation: "worktree" }, ctx), /Unsupported/);
    await assert.rejects(runtime.manager.spawn(runtime.root.id, { prompt: "x", tools: ["nonexistent"] }, ctx), /Unknown/);
  } finally { await runtime.harness.close(ctx); }
});

test("background pending work resumes once and reports completion once", async t => {
  const { faux, open } = await fixture(t);
  let runtime = await open();
  try {
    let started;
    const starting = new Promise(resolve => { started = resolve; });
    faux.setResponses([async (_request, options) => { started(); await new Promise(resolve => options.signal.addEventListener("abort", resolve, { once: true })); return fauxAssistantMessage("never"); }]);
    const child = await runtime.manager.spawn(runtime.root.id, { prompt: "background", run_in_background: true, requestId: "restart" }, ctx);
    await starting;
    await runtime.harness.close(ctx); runtime = await open();
    faux.setResponses([fauxAssistantMessage("resumed result"), fauxAssistantMessage("acknowledged")]);
    runtime.harness.resume();
    const finished = await runtime.manager.result(runtime.root.id, child.id, ctx, { wait: true });
    assert.equal(finished.text, "resumed result");
    await runtime.root.waitForIdle(ctx);
    const watching = await runtime.root.viewState(ctx);
    const view = watching.value; watching.dispose();
    const reports = view.entries.filter(entry => JSON.stringify(entry).includes(`[subagent ${child.id} completed]`));
    assert.equal(reports.length, 1);
  } finally { await runtime.harness.close(ctx); }
});

test("concurrency admission is atomic and stopping joins child work; completed children resume by name", async t => {
  const { faux, open } = await fixture(t, 1);
  const runtime = await open();
  try {
    let started;
    const starting = new Promise(resolve => { started = resolve; });
    faux.setResponses([async (_request, options) => {
      started();
      await new Promise(resolve => options.signal.addEventListener("abort", resolve, { once: true }));
      return fauxAssistantMessage("cancelled");
    }]);
    const child = await runtime.manager.spawn(runtime.root.id, { prompt: "wait", name: "reader", notify: false }, ctx);
    await starting;
    await assert.rejects(runtime.manager.spawn(runtime.root.id, { prompt: "excess" }, ctx), /concurrency limit/);
    const stopped = await runtime.manager.stop(runtime.root.id, "reader", ctx);
    assert.equal(stopped.status, "stopped");
    await (await runtime.harness.conversation(child.id, ctx)).waitForIdle(ctx);
    faux.setResponses([fauxAssistantMessage("continued")]);
    const resumed = await runtime.manager.spawn(runtime.root.id, { prompt: "continue", resume: "reader", name: "reader", run_in_background: false }, ctx);
    assert.equal(resumed.id, child.id);
    assert.equal(resumed.text, "continued");
    faux.setResponses([fauxAssistantMessage("final")]);
    const completed = await runtime.manager.spawn(runtime.root.id, { prompt: "continue again", resume: child.id, run_in_background: false }, ctx);
    assert.equal(completed.text, "final");
  } finally { await runtime.harness.close(ctx); }
});


test("Agent is callable through the model tool seam and foreground returns the child answer", async t => {
  const { faux, open } = await fixture(t);
  const runtime = await open();
  try {
    faux.setResponses([
      fauxAssistantMessage([fauxToolCall("Agent", { prompt: "child task", run_in_background: false, tools: [] })], { stopReason: "toolUse" }),
      fauxAssistantMessage("child answer"),
      request => {
        const toolResult = request.messages.findLast(message => message.role === "toolResult");
        assert.match(JSON.stringify(toolResult), /child answer/);
        return fauxAssistantMessage("parent answer");
      },
    ]);
    const submission = await runtime.root.submit({ type: "input", content: "delegate" }, ctx);
    const settled = await submission.wait(ctx);
    assert.equal(settled.status, "done");
    const children = await runtime.manager.list(runtime.root.id, ctx);
    assert.equal(children.length, 1); assert.equal(children[0].text, "child answer");
  } finally { await runtime.harness.close(ctx); }
});


test("steering joins the running child at a tool boundary and is delivered once", async t => {
  const { faux, open } = await fixture(t);
  const runtime = await open();
  let release;
  const gate = new Promise(resolve => { release = resolve; });
  let started;
  const starting = new Promise(resolve => { started = resolve; });
  try {
    runtime.registry.install(defineExtension({ name: "test-gate", tools: [defineTool({
      name: "gate", parameters: Type.Object({}), description: "Wait for test", replay: "safe",
      execute: async () => { started(); await gate; return { content: [{ type: "text", text: "released" }] }; },
    })] }));
    faux.setResponses([
      fauxAssistantMessage([fauxToolCall("gate", {})], { stopReason: "toolUse" }),
      request => { assert.match(JSON.stringify(request.messages), /correction/); return fauxAssistantMessage("corrected result"); },
    ]);
    const child = await runtime.manager.spawn(runtime.root.id, { prompt: "run gated", notify: false }, ctx);
    await starting;
    const first = await runtime.manager.steer(runtime.root.id, child.id, "correction", ctx, { requestId: "steer-once" });
    const again = await runtime.manager.steer(runtime.root.id, child.id, "correction", ctx, { requestId: "steer-once" });
    assert.equal(first.submissionId, again.submissionId);
    release();
    const finished = await runtime.manager.result(runtime.root.id, child.id, ctx, { wait: true });
    assert.equal(finished.text, "corrected result");
    await assert.rejects(runtime.manager.steer(runtime.root.id, child.id, "too late", ctx), /Only running/);
  } finally { release(); await runtime.harness.close(ctx); }
});


test("custom types apply instructions and enforce scoped nested delegation", async t => {
  const catalog = new Map([
    ["lead", { name: "Lead", instructions: "Lead instructions", allowedSubagents: ["reader"] }],
    ["reader", { name: "Reader", instructions: "Read carefully" }],
  ]);
  const { faux, open } = await fixture(t, 4, { catalog });
  const runtime = await open();
  try {
    await runtime.root.configure({ extensions: [runtime.manager.extension] }, ctx);
    const requests = [];
    faux.setResponses([
      request => { requests.push(request); return fauxAssistantMessage([fauxToolCall("Agent", { prompt: "read", subagent_type: "READER", run_in_background: false })], { stopReason: "toolUse" }); },
      request => { requests.push(request); return fauxAssistantMessage("read result"); },
      fauxAssistantMessage("lead result"),
    ]);
    const lead = await runtime.manager.spawn(runtime.root.id, { prompt: "lead", subagent_type: "LEAD", run_in_background: false }, ctx);
    assert.equal(lead.text, "lead result");
    const fleet = await runtime.manager.fleet(runtime.root.id, ctx);
    const reader = fleet.find(agent => agent.parentId === lead.id);
    assert.equal(reader.depth, 2); assert.equal(reader.text, "read result");
    assert.equal((requests[1].tools ?? []).some(tool => tool.name === "Agent"), false);
    await assert.rejects(runtime.manager.result(runtime.root.id, reader.id, ctx), /Unknown/);
    assert.match(JSON.stringify(requests[0]), /Lead instructions/);
  } finally { await runtime.harness.close(ctx); }
});

test("nested ownership rejects sibling controls and stopping parent joins descendants", async t => {
  const catalog = new Map([["lead", { name: "lead", instructions: "Delegate", allowedSubagents: ["reader"] }], ["reader", { name: "reader", instructions: "Read" }]]);
  const { faux, open } = await fixture(t, 4, { catalog });
  const runtime = await open();
  try {
    await runtime.root.configure({ extensions: [runtime.manager.extension] }, ctx);
    let count = 0, ready;
    const started = new Promise(resolve => { ready = resolve; });
    const pending = async (_request, options) => { if (++count === 2) ready(); await new Promise(resolve => options.signal.addEventListener("abort", resolve, { once: true })); return fauxAssistantMessage("cancelled"); };
    faux.setResponses([pending, pending]);
    const lead = await runtime.manager.spawn(runtime.root.id, { prompt: "wait", subagent_type: "lead", notify: false }, ctx);
    await assert.rejects(runtime.manager.spawn(lead.id, { prompt: "no", subagent_type: "lead" }, ctx), /not allowed/);
    const child = await runtime.manager.spawn(lead.id, { prompt: "wait", subagent_type: "reader", notify: false }, ctx);
    await started;
    await assert.rejects(runtime.manager.stop(lead.id, lead.id, ctx), /Unknown/);
    await runtime.manager.stop(runtime.root.id, lead.id, ctx);
    const fleet = await runtime.manager.fleet(runtime.root.id, ctx);
    assert.equal(fleet.find(agent => agent.id === lead.id).status, "stopped");
    assert.equal(fleet.find(agent => agent.id === child.id).status, "stopped");
    await (await runtime.harness.conversation(child.id, ctx)).waitForIdle(ctx);
  } finally { await runtime.harness.close(ctx); }
});
