import assert from "node:assert/strict";
import { test } from "node:test";
import { BACKGROUND_CONTEXT as ctx } from "@earendil-works/chord/context";
import { createModels } from "@earendil-works/pi-ai/models";
import { fauxAssistantMessage, fauxProvider, fauxToolCall } from "@earendil-works/pi-ai/providers/faux";
import { createRegistry, Harness, MemoryStorage } from "@earendil-works/pi-durable";
import { createSubagentExtension } from "./subagents.mjs";
import { createWorkflowExtension } from "./subagent-workflow.mjs";

test("workflow public tool bounds parallel batches and supplies stage results to the next stage", async () => {
  const faux = fauxProvider();
  const models = createModels(); models.setProvider(faux.provider);
  const registry = createRegistry();
  const harness = await Harness.open(new MemoryStorage(), { registry, models }, ctx);
  try {
    const subagents = createSubagentExtension({ harness, maxConcurrent: 2,
      removeExtensions: ["companyos-subagent-workflow"] });
    registry.install(subagents.extension);
    registry.install(createWorkflowExtension({ subagents }).extension);
    const root = await harness.root(ctx, { agent: { model: { provider: faux.provider.id, modelId: faux.getModel().id } } });
    let synthesis;
    faux.setResponses([
      fauxAssistantMessage(fauxToolCall("SubagentWorkflow", { max_workers: 2, stages: [
        { agents: [{ prompt: "one" }, { prompt: "two" }, { prompt: "three" }] },
        { agents: [{ prompt: "synthesize" }] },
      ] }), { stopReason: "toolUse" }),
      fauxAssistantMessage("first"), fauxAssistantMessage("second"), fauxAssistantMessage("third"),
      request => { synthesis = request; return fauxAssistantMessage("combined"); },
      fauxAssistantMessage("done"),
    ]);
    const input = await root.submit({ type: "input", content: "run workflow" }, ctx);
    assert.equal((await input.wait(ctx)).status, "done");
    const agents = await subagents.list(root.id, ctx);
    assert.equal(agents.length, 4);
    assert.ok(agents.every(agent => agent.status === "completed"));
    assert.match(JSON.stringify(synthesis.messages), /Previous stage results/);
    for (const result of ["first", "second", "third"]) assert.match(JSON.stringify(synthesis.messages), new RegExp(result));
    assert.ok(!(synthesis.tools ?? []).some(tool => tool.name === "SubagentWorkflow"));
  } finally { await harness.close(ctx); }
});

test("workflow rejects an empty later prompt before creating any children", async () => {
  let spawned = 0;
  const { extension } = createWorkflowExtension({ subagents: { spawn() { spawned++; } } });
  await assert.rejects(extension.tools[0].execute({ stages: [{ agents: [{ prompt: "valid" }] },
    { agents: [{ prompt: " " }] }] }, {}, ctx), /nonempty prompt/);
  assert.equal(spawned, 0);
});

test("workflow replay joins existing children and a failed batch prevents the next stage", async () => {
  const children = new Map();
  let spawned = 0;
  const subagents = {
    async spawn(_parent, args) {
      spawned++;
      const child = { id: args.requestId, status: args.prompt === "fail" ? "failed" : "completed", text: args.prompt };
      children.set(child.id, child);
      return child;
    },
    async result(_parent, id) { return children.get(id); },
  };
  const memos = new Map();
  const api = { conversationId: 1, taskId: 7, async memo(key, value, context) {
    if (context !== undefined && !memos.has(key)) memos.set(key, value);
    return memos.get(key);
  } };
  const { extension } = createWorkflowExtension({ subagents });
  const args = { stages: [{ agents: [{ prompt: "fail" }, { prompt: "join me" }] },
    { agents: [{ prompt: "must not run" }] }] };
  const first = await extension.tools[0].execute(args, api, ctx);
  assert.equal(first.details.status, "failed");
  assert.equal(first.details.stages[0].length, 2);
  assert.equal(first.details.stages.length, 1);
  assert.deepEqual(await extension.tools[0].execute(args, api, ctx), first);
  assert.equal(spawned, 2, "replay must join existing children without creating new ones");
});

test("a rejected spawn joins admitted children before reporting the failure", async () => {
  let joined = false;
  let calls = 0;
  const failure = new Error("Subagent concurrency limit reached");
  const subagents = {
    async spawn() { if (++calls === 2) throw failure; return { id: "admitted" }; },
    async result(_parent, id, _ctx, options) {
      assert.equal(id, "admitted");
      assert.equal(options.wait, true);
      joined = true;
      return { id, status: "completed" };
    },
  };
  const api = { taskId: 3, conversationId: 1, async memo(_key, value, context) {
    return context === undefined ? undefined : value;
  } };
  const { extension } = createWorkflowExtension({ subagents });
  await assert.rejects(extension.tools[0].execute({ stages: [{ agents: [
    { prompt: "admit" }, { prompt: "reject" },
  ] }] }, api, ctx), error => {
    assert.equal(joined, true, "admitted work must be joined before rejection reaches the caller");
    return error === failure;
  });
});

test("JavaScript workflow public tool delegates dynamic prompts to real durable children", async () => {
  const faux = fauxProvider();
  const models = createModels(); models.setProvider(faux.provider);
  const registry = createRegistry();
  const harness = await Harness.open(new MemoryStorage(), { registry, models }, ctx);
  try {
    const subagents = createSubagentExtension({ harness, maxConcurrent: 2,
      removeExtensions: ["companyos-subagent-workflow"] });
    registry.install(subagents.extension);
    registry.install(createWorkflowExtension({ subagents }).extension);
    const root = await harness.root(ctx, { agent: { model: { provider: faux.provider.id, modelId: faux.getModel().id } } });
    faux.setResponses([
      fauxAssistantMessage(fauxToolCall("SubagentWorkflow", {args:{target:"routes"},
        script:"export const meta={name:'discover',description:'discover'}; const found = await agent('List '+args.target); return await agent('Check '+found);"}), {stopReason:"toolUse"}),
      fauxAssistantMessage("route-a"), request=> {
        assert.match(JSON.stringify(request.messages), /Check route-a/);
        return fauxAssistantMessage("verified");
      }, fauxAssistantMessage("done"),
    ]);
    const input = await root.submit({type:"input",content:"run scripted workflow"},ctx);
    assert.equal((await input.wait(ctx)).status,"done");
    assert.equal((await subagents.list(root.id,ctx)).length,2);
    const context=await root.context(ctx);
    const result=context.entries.find(entry=>entry.kind==="pi.tool-result");
    assert.equal(result.model[0].details.result,"verified");
  } finally {await harness.close(ctx);}
});

test("aborting a declarative workflow stops and joins a child admitted during cancellation", async () => {
  const controller = new AbortController();
  const context = { ...ctx, abortSignal: controller.signal };
  let active = false;
  let joined = false;
  const subagents = {
    async spawn() { active = true; controller.abort(new Error("parent stopped")); return { id: "late" }; },
    async stop(_parent, _id, cleanup) { cleanup.abortSignal?.throwIfAborted(); active = false; },
    async result(_parent, id, cleanup) {
      cleanup.abortSignal?.throwIfAborted();
      assert.equal(active, false, "child must be stopped before cleanup completes");
      joined = true;
      return { id, status: "stopped" };
    },
  };
  const api = { taskId: 10, conversationId: 1, async memo(_key, value, context) {
    if (context !== undefined) context.abortSignal?.throwIfAborted();
    return context === undefined ? undefined : value;
  } };
  const { extension } = createWorkflowExtension({ subagents });
  await assert.rejects(extension.tools[0].execute({ stages: [{ agents: [{ prompt: "work" }] }] }, api, context), /parent stopped|Workflow aborted/);
  assert.equal(active, false, "aborted workflow must leave no active child");
  assert.equal(joined, true, "workflow must await child cleanup before rejecting");
});
