import assert from "node:assert/strict";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { Memory } from "./memory.mjs";

test("child summary trees and frozen turns remain isolated across reopen", async t => {
  const dir = await mkdtemp(join(tmpdir(), "child-memory-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const path = join(dir, "memory.sqlite");
  const options = { summarize: async () => { throw new Error("short text needs no compressor"); } };
  let root = Memory.open(path, options);
  let child = Memory.open(path, { ...options, namespace: "first" });
  root.append([{ kind: "user", text: "parent secret", date: new Date(), entry: 1 }], 1);
  child.append([{ kind: "user", text: "child fact", date: new Date(), entry: 2 }], 2);
  await Promise.all([root.settle(), child.settle()]);
  const frozen = child.freezeTurn(3);
  assert.doesNotMatch(child.render(), /parent secret/);
  assert.doesNotMatch(root.render(), /child fact/);
  root.close(); child.close();
  root = Memory.open(path, options);
  child = Memory.open(path, { ...options, namespace: "first" });
  try {
    assert.equal(root.projected, 1);
    assert.equal(child.projected, 2);
    assert.deepEqual(child.turn(3), frozen);
    assert.match(child.render(), /child fact/);
    assert.doesNotMatch(child.render(), /parent secret/);
  } finally { root.close(); child.close(); }
});

test("runtime delegates with isolated OptChat context and recovers the child's memory", async t => {
  const { BACKGROUND_CONTEXT: ctx } = await import("@earendil-works/chord/context");
  const { createModels } = await import("@earendil-works/pi-ai/models");
  const { fauxAssistantMessage, fauxProvider } = await import("@earendil-works/pi-ai/providers/faux");
  const { createRegistry } = await import("@earendil-works/pi-durable");
  const { nodeHost } = await import("./node-host.mjs");
  const { openRuntime } = await import("./runtime.mjs");
  const { resolveSessionStorage } = await import("./storage.mjs");
  const dir = await mkdtemp(join(tmpdir(), "child-runtime-memory-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const config = await resolveSessionStorage({ COMPANYOS_DATA_HOME: dir, COMPANYOS_SESSION: "children" }, dir);
  const faux = fauxProvider();
  const models = createModels(); models.setProvider(faux.provider);
  const agent = { model: { provider: faux.provider.id, modelId: faux.getModel().id } };
  const open = () => openRuntime(nodeHost(config, { agent,
    openMemory: (path, namespace) => Memory.open(path, { namespace,
      summarize: async () => fauxAssistantMessage("summary") }),
  }), { models, registry: createRegistry(), agent }, ctx);
  let runtime = await open();
  try {
    faux.setResponses([fauxAssistantMessage("parent-only detail")]);
    await runtime.submit("parent confidential fact");
    let childRequest;
    faux.setResponses([request => { childRequest = request; return fauxAssistantMessage("child answer"); }]);
    const child = await runtime.subagents.spawn(runtime.root.id, { prompt: "isolated assignment", run_in_background: false }, ctx);
    assert.equal(child.status, "completed");
    assert.equal(child.text, "child answer");
    assert.doesNotMatch(JSON.stringify(childRequest.messages), /parent confidential fact|parent-only detail/);
    assert.match(JSON.stringify(childRequest.messages), /<chat>/);
    await runtime.close(); runtime = await open();
    assert.equal((await runtime.subagents.result(runtime.root.id, child.id, ctx)).text, "child answer");
    const memory = Memory.open(config.memoryPath, { namespace: Buffer.from(String(child.conversationId)).toString("hex"),
      summarize: async () => fauxAssistantMessage("summary") });
    try { assert.match(memory.render(), /isolated assignment/); }
    finally { memory.close(); }
  } finally { await runtime.close(); }
});
